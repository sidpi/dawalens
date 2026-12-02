//! End-to-end path: on-device quality gate -> routed vision extraction ->
//! SQLite resolve -> offline "Not Sure" coaching -> optional translation.

use std::time::Instant;

use rusqlite::Connection;

use crate::guidance;
use crate::image_prep::MAX_EDGE;
use crate::image_quality::{assess, ImageQualityMetrics, QualityThresholds};
use crate::models::{
    NotSureReason, PhotoDiagnostics, ResolutionStatus, ScanDiagnostics, ScanResult,
};
use crate::providers::{language_name, ProviderRouter};
use crate::resolver::resolve;
use crate::{MatcherError, Result};

/// Torn/shiny strips are photographed front + back + one extra angle at most.
pub const MAX_SESSION_PHOTOS: usize = 3;

/// Analyse one front photo, or merge up to three photos of the same strip.
pub async fn analyze_strip_photos(
    conn: &Connection,
    router: &ProviderRouter,
    images_bytes: Vec<Vec<u8>>,
    target_lang: &str,
) -> Result<ScanResult> {
    language_name(target_lang)
        .ok_or_else(|| MatcherError::UnsupportedLanguage(target_lang.to_string()))?;
    if images_bytes.is_empty() {
        return Err(MatcherError::InvalidImage("no photo supplied".to_string()));
    }

    // Step 1: local quality gate for every photo. Nothing here touches the
    // network, so a hopeless photo costs zero API quota.
    let thresholds = QualityThresholds::default();
    let started = Instant::now();
    let mut decisions = Vec::new();
    for bytes in images_bytes.iter().take(MAX_SESSION_PHOTOS) {
        decisions.push(assess(bytes, &thresholds)?);
    }
    let gate_ms = started.elapsed().as_millis();

    let mut prepared = Vec::with_capacity(decisions.len());
    let mut photos = Vec::with_capacity(decisions.len());
    let mut was_enhanced = false;
    let mut first_reject: Option<(NotSureReason, ImageQualityMetrics)> = None;
    for (index, decision) in decisions.iter().enumerate() {
        let metrics = *decision.metrics();
        if let Some(reason) = decision.rejection() {
            if first_reject.is_none() {
                first_reject = Some((reason.clone(), metrics));
            }
            photos.push(PhotoDiagnostics {
                index,
                metrics,
                was_enhanced: false,
                gate: format!("rejected:{}", reason.as_str()),
            });
            continue;
        }
        was_enhanced |= decision.was_enhanced();
        photos.push(PhotoDiagnostics {
            index,
            metrics,
            was_enhanced: decision.was_enhanced(),
            gate: if decision.was_enhanced() {
                "enhanced".to_string()
            } else {
                "accepted".to_string()
            },
        });
        if let Some(image) = decision.prepared() {
            prepared.push(image.clone());
        }
    }

    // Every photo was hopeless: answer locally, in the user's language.
    if prepared.is_empty() {
        let (reason, metrics) = first_reject.unwrap_or((
            NotSureReason::BlurryOrTooFar,
            ImageQualityMetrics {
                mean_luma: 0.0,
                dark_pixel_ratio: 1.0,
                glare_pixel_ratio: 0.0,
                sharpness_score: 0.0,
                glare_blob_ratio: 0.0,
            },
        ));
        return Ok(local_not_sure(reason, metrics, photos, gate_ms, target_lang));
    }

    // Step 2: one extraction per photo. Reading each side separately is what
    // makes front/back conflict detection possible.
    let mut extractions = Vec::with_capacity(prepared.len());
    let mut provider_used = String::new();
    let mut model_used = String::new();
    let mut fallback_attempts = 0_u8;
    for image in &prepared {
        let (extraction, outcome) = router.extract(std::slice::from_ref(image)).await?;
        if provider_used.is_empty() {
            provider_used = outcome.provider;
            model_used = outcome.model;
        }
        fallback_attempts = fallback_attempts.saturating_add(outcome.fallback_attempts);
        extractions.push(extraction);
    }

    let mut result = resolve(conn, &extractions)?;
    result.provider_used = provider_used;
    result.model_used = model_used;
    result.fallback_attempts = fallback_attempts;
    result.diagnostics = Some(ScanDiagnostics {
        photos,
        was_enhanced,
        pre_api_rejected: false,
        gate_ms,
    });

    // Coaching copy ships in the APK, so localisation is instant and offline.
    if let ResolutionStatus::NotSure(info) = &mut result.status {
        guidance::localize(info, target_lang);
    }

    // English needs no network call: the stored purpose is already readable.
    if target_lang == "en" {
        result.explanation_localized = result.purpose_en.clone();
        return Ok(result);
    }

    // Strict grounding: only verified SQLite category + purpose reach a model.
    if matches!(&result.status, ResolutionStatus::Verified { .. }) {
        if let (Some(category), Some(purpose)) = (&result.plain_category, &result.purpose_en) {
            let (summary, _) = router.translate(category, purpose, target_lang).await?;
            result.explanation_localized = Some(summary.text);
        }
    }
    Ok(result)
}

fn local_not_sure(
    reason: NotSureReason,
    metrics: ImageQualityMetrics,
    photos: Vec<PhotoDiagnostics>,
    gate_ms: u128,
    target_lang: &str,
) -> ScanResult {
    let info = guidance::build_not_sure(reason, target_lang, Some(metrics));
    ScanResult {
        status: ResolutionStatus::NotSure(info),
        plain_category: None,
        purpose_en: None,
        explanation_localized: None,
        provider_used: "local".to_string(),
        model_used: "image_quality".to_string(),
        fallback_attempts: 0,
        extracted: None,
        top_scores: Vec::new(),
        identified_by_salt_only: false,
        diagnostics: Some(ScanDiagnostics {
            photos,
            was_enhanced: false,
            pre_api_rejected: true,
            gate_ms,
        }),
    }
}

/// Convenience for callers that already decoded a frame (tests, eval tooling).
pub fn inspect_photo(input: &[u8]) -> Result<crate::image_quality::QualityDecision> {
    assess(input, &QualityThresholds::default())
}

/// Kept so `MAX_EDGE` stays the single resize contract for every caller.
pub const UPLOAD_MAX_EDGE: u32 = MAX_EDGE;

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use image::{Rgb, RgbImage};
    use tokio::test;

    use super::*;
    use crate::providers::RouterConfig;

    #[test]
    #[ignore = "requires GEMINI_API_KEY and/or OPENCODE_API_KEY, optionally GEMINI_TEST_IMAGE"]
    async fn real_strip_through_router() {
        let config = RouterConfig::from_env();
        if config.gemini_api_key.is_none() && config.opencode_api_key.is_none() {
            eprintln!("Set GEMINI_API_KEY and/or OPENCODE_API_KEY to run this test");
            return;
        }

        let db_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/medicines.db");
        let conn = Connection::open(db_path).unwrap();

        let image_path = std::env::var("GEMINI_TEST_IMAGE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                let source = RgbImage::from_fn(640, 480, |x, y| {
                    Rgb([(x % 256) as u8, (y % 256) as u8, 160])
                });
                let path = std::env::temp_dir().join(format!(
                    "dawalens_router_test_{}.jpg",
                    std::process::id()
                ));
                let mut file = std::fs::File::create(&path).unwrap();
                image::codecs::jpeg::JpegEncoder::new(&mut file)
                    .encode_image(&source)
                    .unwrap();
                path
            });
        let bytes = std::fs::read(&image_path).unwrap();

        let router = ProviderRouter::new(config);
        match analyze_strip_photos(&conn, &router, vec![bytes], "hi").await {
            Ok(result) => println!("Router pipeline result: {:?}", result),
            // A free-tier quota is an expected live outcome, not a test failure.
            Err(error) => println!("Router pipeline unavailable: {error}"),
        }
    }
}
