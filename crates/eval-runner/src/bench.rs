//! Benchmark execution: on-device gate + routed vision call per photo(s),
//! rate-capped with exponential backoff on quota errors.

use std::path::Path;
use std::time::{Duration, Instant};

use core_matcher::image_quality::ImageQualityMetrics;
use core_matcher::normalizer::canonical_salt;
use core_matcher::pipeline::analyze_strip_photos;
use core_matcher::providers::{ModelTarget, ProviderKind, ProviderRouter, RouterConfig};
use core_matcher::{MatcherError, NotSureReason, ResolutionStatus, ScanResult};
use rusqlite::Connection;

use crate::cli::Args;
use crate::truth::GroundTruth;

/// Quota errors are retried instead of aborting the whole run.
pub const MAX_RATE_LIMIT_RETRIES: u32 = 3;

/// Abstention buckets, kept stable for the per-reason breakdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbstainReason {
    FlipStripRequired,
    RetakeRequired,
    TooDark,
    HeavyGlare,
    BlurryOrTooFar,
    TornStripAmbiguous,
    ConflictingPhotos,
    LowConfidence,
    NotInDatabase,
}

impl AbstainReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            AbstainReason::FlipStripRequired => "flip_strip_required",
            AbstainReason::RetakeRequired => "retake_required",
            AbstainReason::TooDark => "too_dark",
            AbstainReason::HeavyGlare => "heavy_glare",
            AbstainReason::BlurryOrTooFar => "blurry_or_too_far",
            AbstainReason::TornStripAmbiguous => "torn_strip_ambiguous",
            AbstainReason::ConflictingPhotos => "conflicting_photos",
            AbstainReason::LowConfidence => "low_confidence",
            AbstainReason::NotInDatabase => "not_in_database",
        }
    }

    fn from_reason(reason: &NotSureReason) -> Self {
        match reason {
            NotSureReason::TooDark => AbstainReason::TooDark,
            NotSureReason::HeavyGlare => AbstainReason::HeavyGlare,
            NotSureReason::BlurryOrTooFar => AbstainReason::BlurryOrTooFar,
            NotSureReason::TornStripAmbiguous { .. } => AbstainReason::TornStripAmbiguous,
            NotSureReason::ConflictingPhotos { .. } => AbstainReason::ConflictingPhotos,
            NotSureReason::LowConfidence { .. } => AbstainReason::LowConfidence,
            NotSureReason::NotInDatabase { .. } => AbstainReason::NotInDatabase,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Verdict {
    /// `Verified`, with whatever the resolver could actually confirm.
    Verified {
        brand: Option<String>,
        salt: Option<String>,
        release: Option<String>,
        salt_only: bool,
    },
    Abstained {
        reason: AbstainReason,
    },
    Error(String),
}

impl Verdict {
    /// Short label for the per-photo progress line.
    pub fn label(&self) -> String {
        match self {
            Verdict::Verified {
                brand,
                salt,
                salt_only,
                ..
            } => match (brand, salt) {
                (Some(brand), _) => format!("verified {brand}"),
                (None, Some(salt)) if *salt_only => format!("verified salt {salt}"),
                (None, Some(salt)) => format!("verified {salt}"),
                (None, None) => "verified".to_string(),
            },
            Verdict::Abstained { reason } => format!("abstained ({})", reason.as_str()),
            Verdict::Error(message) => format!("error: {message}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RowOutcome {
    pub truth: GroundTruth,
    pub verdict: Verdict,
    pub latency_ms: u128,
    /// Time the on-device quality gate spent, in ms.
    pub gate_ms: u128,
    /// True when the gate rejected locally, without a provider call.
    pub pre_api_rejected: bool,
    pub was_enhanced: bool,
    pub metrics: Option<ImageQualityMetrics>,
    pub model: String,
    pub retries: u32,
}

pub struct Harness {
    router: ProviderRouter,
    conn: Connection,
    min_interval: Duration,
    last_call: Option<Instant>,
    model_label: String,
}

fn router_config(args: &Args, api_key: String) -> Result<(RouterConfig, String), String> {
    let model = args.resolved_model()?;
    let kind = args.provider_kind();
    let target = ModelTarget::new(kind, model.clone());

    let mut config = RouterConfig::default();
    // One target only: the benchmark must not silently fall back to another
    // provider, otherwise the accuracy numbers would describe a mixture.
    config.route_order = vec![target.clone()];
    config.translation_order = vec![target];

    if let Some(base_url) = args.resolved_base_url()? {
        config.opencode_base_url = base_url;
    }

    match kind {
        ProviderKind::Gemini => config.gemini_api_key = Some(api_key),
        ProviderKind::OpenCodeZen => config.opencode_api_key = Some(api_key),
    }

    Ok((config, model))
}

impl Harness {
    pub fn new(args: &Args, api_key: String) -> Result<Self, String> {
        if !args.db.exists() {
            return Err(format!(
                "database {} does not exist; build it with `cargo run -p db-builder -- --out {}`",
                args.db.display(),
                args.db.display()
            ));
        }

        let (config, model) = router_config(args, api_key)?;
        let conn = Connection::open(&args.db)
            .map_err(|error| format!("cannot open {}: {error}", args.db.display()))?;
        let rpm = args.rpm.max(1);

        Ok(Self {
            router: ProviderRouter::new(config),
            conn,
            min_interval: Duration::from_secs_f64(60.0 / f64::from(rpm)),
            last_call: None,
            model_label: model,
        })
    }

    /// Spaces requests so the run never exceeds `--rpm`.
    async fn throttle(&mut self) {
        if let Some(last) = self.last_call {
            let elapsed = last.elapsed();
            if elapsed < self.min_interval {
                tokio::time::sleep(self.min_interval - elapsed).await;
            }
        }
        self.last_call = Some(Instant::now());
    }

    pub async fn run_row(&mut self, truth: GroundTruth, images_dir: &Path) -> RowOutcome {
        let mut images = Vec::with_capacity(truth.filenames.len());
        for name in &truth.filenames {
            let path = images_dir.join(name);
            match std::fs::read(&path) {
                Ok(bytes) => images.push(bytes),
                Err(error) => {
                    return self.error(
                        truth,
                        0,
                        format!("cannot read {}: {error}", path.display()),
                    )
                }
            }
        }

        let mut attempt = 0_u32;
        loop {
            self.throttle().await;
            let started = Instant::now();
            let result = analyze_strip_photos(&self.conn, &self.router, images.clone(), "en").await;
            let latency_ms = started.elapsed().as_millis();

            match result {
                Ok(scan) => return self.success(truth, scan, latency_ms, attempt),
                Err(MatcherError::RateLimited { retry_after_secs })
                    if attempt < MAX_RATE_LIMIT_RETRIES =>
                {
                    attempt += 1;
                    // Exponential backoff, but never sooner than the provider asked.
                    let backoff = (2_u64.pow(attempt) * 2).max(retry_after_secs.min(60));
                    eprintln!(
                        "    rate limited on {}; waiting {}s (retry {}/{})",
                        truth.filename(),
                        backoff,
                        attempt,
                        MAX_RATE_LIMIT_RETRIES
                    );
                    tokio::time::sleep(Duration::from_secs(backoff)).await;
                }
                Err(error) => return self.error(truth, attempt, error.to_string()),
            }
        }
    }

    fn success(
        &self,
        truth: GroundTruth,
        scan: ScanResult,
        latency_ms: u128,
        retries: u32,
    ) -> RowOutcome {
        let diagnostics = scan.diagnostics.clone();
        let gate_ms = diagnostics.as_ref().map(|d| d.gate_ms).unwrap_or(0);
        let pre_api_rejected = diagnostics
            .as_ref()
            .is_some_and(|d| d.pre_api_rejected);
        let was_enhanced = diagnostics.as_ref().is_some_and(|d| d.was_enhanced);
        let metrics = diagnostics
            .as_ref()
            .and_then(|d| d.photos.first().map(|photo| photo.metrics))
            .or(match &scan.status {
                ResolutionStatus::NotSure(info) => info.metrics,
                _ => None,
            });

        let verdict = match &scan.status {
            ResolutionStatus::Verified { medicine, .. } => {
                let salt = medicine
                    .as_ref()
                    .map(|row| row.canonical_salt_key.clone())
                    .or_else(|| {
                        // Salt-only verification has no brand row; rebuild the key
                        // from what the model actually read.
                        let extraction = scan.extracted.as_ref()?;
                        let mut parts = extraction.salt_text.clone().unwrap_or_default();
                        let mut strengths = extraction.strengths.clone();
                        if parts.is_empty() {
                            return extraction
                                .composition_text
                                .as_deref()
                                .map(canonical_salt)
                                .filter(|key| !key.is_empty());
                        }
                        parts.append(&mut strengths);
                        let key = canonical_salt(&parts.join(" + "));
                        if key.is_empty() {
                            None
                        } else {
                            Some(key)
                        }
                    });
                Verdict::Verified {
                    brand: medicine.as_ref().map(|row| row.brand_name.clone()),
                    salt,
                    release: medicine.as_ref().map(|row| row.release_type.clone()),
                    salt_only: scan.identified_by_salt_only,
                }
            }
            ResolutionStatus::NotSure(info) => Verdict::Abstained {
                reason: AbstainReason::from_reason(&info.reason),
            },
            ResolutionStatus::FlipStripRequired { .. } => Verdict::Abstained {
                reason: AbstainReason::FlipStripRequired,
            },
            ResolutionStatus::RetakeRequired { .. } => Verdict::Abstained {
                reason: AbstainReason::RetakeRequired,
            },
            ResolutionStatus::NotInDatabase { .. } => Verdict::Abstained {
                reason: AbstainReason::NotInDatabase,
            },
        };

        RowOutcome {
            truth,
            verdict,
            latency_ms,
            gate_ms,
            pre_api_rejected,
            was_enhanced,
            metrics,
            model: scan.model_used,
            retries,
        }
    }

    fn error(&self, truth: GroundTruth, retries: u32, message: String) -> RowOutcome {
        RowOutcome {
            truth,
            verdict: Verdict::Error(message),
            latency_ms: 0,
            gate_ms: 0,
            pre_api_rejected: false,
            was_enhanced: false,
            metrics: None,
            model: self.model_label.clone(),
            retries,
        }
    }

    pub fn model(&self) -> &str {
        &self.model_label
    }
}
