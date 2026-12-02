use serde::{Deserialize, Serialize};

use crate::image_quality::ImageQualityMetrics;

/// One photographed strip side. Two entries can be merged (front + back).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StripExtraction {
    pub brand_text: Option<String>,
    pub composition_text: Option<String>,
    /// "none" when the photo is clean; otherwise e.g. "blur", "glare", "cut_off".
    pub quality_issue: String,
    pub confidence: f64,
    /// True when foil glare or a scissor cut hides part of the printed text.
    #[serde(default)]
    pub is_cut_or_partial: bool,
    /// Active ingredients the model actually saw printed on the strip.
    #[serde(default)]
    pub salt_text: Option<Vec<String>>,
    /// Strength tokens the model actually saw printed on the strip.
    #[serde(default)]
    pub strengths: Vec<String>,
}

impl StripExtraction {
    pub fn has_text(&self) -> bool {
        self.brand_text
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
            || self
                .composition_text
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
            || self
                .salt_text
                .as_ref()
                .is_some_and(|salts| salts.iter().any(|salt| !salt.trim().is_empty()))
    }
}

/// A brand row returned as a match candidate or as the verified medicine.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Medicine {
    pub id: i64,
    pub brand_name: String,
    #[serde(default)]
    pub brand_core_alias: String,
    pub manufacturer: String,
    pub price_inr: f64,
    pub pack_size: String,
    pub canonical_salt_key: String,
    pub raw_composition: String,
    pub release_type: String,
    pub dosage_form: String,
    pub therapeutic_class: String,
    pub plain_category: String,
    pub common_use_en: String,
    #[serde(default)]
    pub safety_caution: Option<String>,
    #[serde(default)]
    pub source_count: i32,
    pub score: f64,
}

/// A Janaushadhi (PMBJP) generic. Only exact salt + release joins are returned.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GenericMatch {
    pub drug_code: String,
    pub generic_name: String,
    pub canonical_salt_key: String,
    pub release_type: String,
    pub unit_size: String,
    pub mrp_inr: f64,
    pub score: f64,
}

/// Why the app refuses to commit to a medicine. Serialised with a `reason` tag:
/// `{ "reason": "torn_strip_ambiguous", "possible_variants": [...] }`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum NotSureReason {
    TooDark,
    HeavyGlare,
    BlurryOrTooFar,
    TornStripAmbiguous {
        /// e.g. `["Telma 40", "Telma-H"]` — never a guess between them.
        possible_variants: Vec<String>,
    },
    ConflictingPhotos {
        /// e.g. "Photo 1 and Photo 2 disagree on active salt".
        summary: String,
    },
    LowConfidence {
        partial_text_seen: Option<String>,
    },
    NotInDatabase {
        extracted_brand: Option<String>,
        extracted_salts: Vec<String>,
    },
}

impl NotSureReason {
    /// Short English badge used on the coaching screen and debug panel.
    pub fn badge_en(&self) -> &'static str {
        match self {
            NotSureReason::TooDark => "Too Dark",
            NotSureReason::HeavyGlare => "Shiny Glare",
            NotSureReason::BlurryOrTooFar => "Blurry",
            NotSureReason::TornStripAmbiguous { .. } => "Torn Strip — Need Back Side",
            NotSureReason::ConflictingPhotos { .. } => "Photos Do Not Match",
            NotSureReason::LowConfidence { .. } => "Name Only Partly Read",
            NotSureReason::NotInDatabase { .. } => "Not In Our List",
        }
    }

    /// Stable snake_case id for analytics and the eval runner buckets.
    pub fn as_str(&self) -> &'static str {
        match self {
            NotSureReason::TooDark => "too_dark",
            NotSureReason::HeavyGlare => "heavy_glare",
            NotSureReason::BlurryOrTooFar => "blurry_or_too_far",
            NotSureReason::TornStripAmbiguous { .. } => "torn_strip_ambiguous",
            NotSureReason::ConflictingPhotos { .. } => "conflicting_photos",
            NotSureReason::LowConfidence { .. } => "low_confidence",
            NotSureReason::NotInDatabase { .. } => "not_in_database",
        }
    }
}

/// The one-tap recovery the coaching screen offers. The string values are the
/// contract used by `src/types/ipc.ts`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RecommendedAction {
    EnableTorchAndRetake,
    DisableFlashAndTilt,
    HoldSteadyRetake,
    AddBackPhoto,
    FreshScan,
}

/// Everything the "Not Sure" screen needs, serialised inside `ResolutionStatus`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NotSureInfo {
    pub reason: NotSureReason,
    pub headline_en: String,
    pub coaching_tip_en: String,
    /// Bundled offline translation (7 Indian languages), filled by the pipeline.
    #[serde(default)]
    pub headline_localized: Option<String>,
    #[serde(default)]
    pub coaching_tip_localized: Option<String>,
    pub recommended_action: RecommendedAction,
    pub can_append_photo: bool,
    /// Only present for local pre-API photo rejections.
    #[serde(default)]
    pub metrics: Option<ImageQualityMetrics>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum ResolutionStatus {
    RetakeRequired {
        tip: String,
    },
    FlipStripRequired {
        candidates: Vec<Medicine>,
        prompt: String,
    },
    Verified {
        /// None when only the composition side was readable.
        medicine: Option<Medicine>,
        generic_alternative: Option<GenericMatch>,
    },
    /// The zero-guess path: the app explains what to fix instead of matching.
    NotSure(NotSureInfo),
    NotInDatabase {
        extracted_brand: Option<String>,
        extracted_salts: Vec<String>,
        strengths: Vec<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScoreDebug {
    pub brand_name: String,
    pub score: f64,
}

/// Per-photo on-device inspection, kept for threshold tuning on real phones.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PhotoDiagnostics {
    pub index: usize,
    pub metrics: ImageQualityMetrics,
    pub was_enhanced: bool,
    /// `"accepted"`, `"enhanced"` or `"rejected:<reason>"`.
    pub gate: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScanDiagnostics {
    pub photos: Vec<PhotoDiagnostics>,
    pub was_enhanced: bool,
    /// True when the on-device gate answered without a vision request.
    pub pre_api_rejected: bool,
    /// Time spent decoding + measuring + enhancing, in milliseconds (< 30 ms goal).
    pub gate_ms: u128,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScanResult {
    pub status: ResolutionStatus,
    pub plain_category: Option<String>,
    pub purpose_en: Option<String>,
    /// Plain-language purpose in the user's language; None until translated.
    pub explanation_localized: Option<String>,
    pub provider_used: String,
    pub model_used: String,
    pub fallback_attempts: u8,
    #[serde(default)]
    pub extracted: Option<StripExtraction>,
    #[serde(default)]
    pub top_scores: Vec<ScoreDebug>,
    /// True when the composition side alone identified the medicine.
    #[serde(default)]
    pub identified_by_salt_only: bool,
    #[serde(default)]
    pub diagnostics: Option<ScanDiagnostics>,
}
