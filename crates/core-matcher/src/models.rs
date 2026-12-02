use serde::{Deserialize, Serialize};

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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum ResolutionStatus {
    RetakeRequired { tip: String },
    FlipStripRequired { candidates: Vec<Medicine>, prompt: String },
    Verified {
        /// None when only the composition side was readable.
        medicine: Option<Medicine>,
        generic_alternative: Option<GenericMatch>,
    },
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
}
