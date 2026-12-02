//! Multi-provider vision router: Gemini 3.5 Flash-Lite + OpenCode Zen free VLMs.

pub mod gemini;
pub mod opencode_zen;
pub mod router;

use serde::{Deserialize, Serialize};

use crate::image_prep::PreparedImage;
use crate::StripExtraction;

pub use router::ProviderRouter;

/// Shared by both providers. Never infer hidden salts or cut-off suffixes.
pub const MEDICAL_EXTRACTION_PROMPT: &str = "Transcribe ONLY characters visibly printed on the medicine strip or box. Never guess cut-off suffixes (-H, -GP, -AM, -D, SR, ER, XL) or invent common medicine names such as Amoxil, Paracetamol, or Aspirin. Return only what is printed in brand_text, salt_text and strengths. If the strip is blank, blurry, glary, or unreadable, return brand_text: null, salt_text: [], strengths: [], quality_issue: \"unreadable\", and confidence: 0.0. If aluminium foil glare, blur, or a scissor cut obscures brand or salt text, set is_cut_or_partial to true and lower confidence. Keep exact visible fragments, even incomplete. Set quality_issue to 'none' only when print is fully clear, otherwise 'glare', 'blur', 'cut_off', or 'unreadable'. Return the requested JSON object.";

pub const GEMINI_VISION_MODEL: &str = "gemini-3.5-flash-lite";

/// Vision-capable free OpenCode Zen models in fallback priority order.
/// Text-only models and unstable stealth alphas are deliberately excluded.
pub const OPENCODE_VISION_MODELS: &[&str] = &[
    "deepseek-v4.1-flash-free",
    "hy4-flash-free",
    "nemotron-3.5-super-vl-free",
    "mimo-v2.6-flash-free",
];

pub const DEFAULT_OPENCODE_BASE_URL: &str = "https://opencode.ai/zen/v1";
pub const DEFAULT_TIMEOUT_SECS: u64 = 25;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    Gemini,
    OpenCodeZen,
}

impl ProviderKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProviderKind::Gemini => "gemini",
            ProviderKind::OpenCodeZen => "opencode_zen",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ModelTarget {
    pub provider: ProviderKind,
    pub model: String,
}

impl ModelTarget {
    pub fn new(provider: ProviderKind, model: impl Into<String>) -> Self {
        Self {
            provider,
            model: model.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalizedSummary {
    pub text: String,
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum ProviderError {
    #[error("missing API key")]
    NoApiKey,
    #[error("authentication failed: HTTP {0}")]
    Auth(u16),
    #[error("rate limited; retry after {retry_after_secs}s")]
    RateLimited { retry_after_secs: u64 },
    #[error("HTTP {0}: {1}")]
    Http(u16, String),
    #[error("network error: {0}")]
    Network(String),
    #[error("parse error: {0}")]
    Parse(String),
    #[error("vision not supported: {0}")]
    VisionNotSupported(String),
}

#[async_trait::async_trait]
pub trait VisionProvider: Send + Sync {
    async fn extract_strip(
        &self,
        prepared_images: &[PreparedImage],
        model: &str,
    ) -> Result<StripExtraction, ProviderError>;

    async fn translate_summary(
        &self,
        category: &str,
        use_en: &str,
        target_lang: &str,
        model: &str,
    ) -> Result<LocalizedSummary, ProviderError>;
}

fn default_base_url() -> String {
    DEFAULT_OPENCODE_BASE_URL.to_string()
}

fn default_route_order() -> Vec<ModelTarget> {
    let mut route = vec![ModelTarget::new(ProviderKind::Gemini, GEMINI_VISION_MODEL)];
    route.extend(
        OPENCODE_VISION_MODELS
            .iter()
            .map(|model| ModelTarget::new(ProviderKind::OpenCodeZen, *model)),
    );
    route
}

fn default_translation_order() -> Vec<ModelTarget> {
    vec![
        ModelTarget::new(ProviderKind::Gemini, GEMINI_VISION_MODEL),
        ModelTarget::new(ProviderKind::OpenCodeZen, "hy4-flash-free"),
    ]
}

/// Serializable so Phase 3/4 can persist it straight into tauri-plugin-store.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RouterConfig {
    pub gemini_api_key: Option<String>,
    pub opencode_api_key: Option<String>,
    #[serde(default = "default_base_url")]
    pub opencode_base_url: String,
    #[serde(default = "default_route_order")]
    pub route_order: Vec<ModelTarget>,
    #[serde(default = "default_translation_order")]
    pub translation_order: Vec<ModelTarget>,
    #[serde(default = "default_timeout")]
    pub request_timeout_secs: u64,
}

fn default_timeout() -> u64 {
    DEFAULT_TIMEOUT_SECS
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            gemini_api_key: None,
            opencode_api_key: None,
            opencode_base_url: default_base_url(),
            route_order: default_route_order(),
            translation_order: default_translation_order(),
            request_timeout_secs: DEFAULT_TIMEOUT_SECS,
        }
    }
}

impl RouterConfig {
    pub fn gemini_first(
        gemini_key: impl Into<Option<String>>,
        opencode_key: impl Into<Option<String>>,
    ) -> Self {
        Self {
            gemini_api_key: gemini_key.into(),
            opencode_api_key: opencode_key.into(),
            ..Self::default()
        }
    }

    pub fn opencode_first(
        opencode_key: impl Into<Option<String>>,
        gemini_key: impl Into<Option<String>>,
    ) -> Self {
        let mut route: Vec<ModelTarget> = OPENCODE_VISION_MODELS
            .iter()
            .map(|model| ModelTarget::new(ProviderKind::OpenCodeZen, *model))
            .collect();
        route.push(ModelTarget::new(ProviderKind::Gemini, GEMINI_VISION_MODEL));
        Self {
            gemini_api_key: gemini_key.into(),
            opencode_api_key: opencode_key.into(),
            route_order: route,
            translation_order: vec![
                ModelTarget::new(ProviderKind::OpenCodeZen, "hy4-flash-free"),
                ModelTarget::new(ProviderKind::Gemini, GEMINI_VISION_MODEL),
            ],
            ..Self::default()
        }
    }

    pub fn from_env() -> Self {
        let read = |name: &str| {
            std::env::var(name)
                .ok()
                .filter(|value| !value.trim().is_empty())
        };
        Self {
            gemini_api_key: read("GEMINI_API_KEY"),
            opencode_api_key: read("OPENCODE_API_KEY"),
            ..Self::default()
        }
    }
}

pub(crate) fn key_present(key: &Option<String>) -> bool {
    key.as_deref().is_some_and(|value| !value.trim().is_empty())
}

pub(crate) fn normalize_extraction(mut extraction: StripExtraction) -> StripExtraction {
    if extraction.quality_issue == "unreadable" {
        extraction.brand_text = None;
        extraction.composition_text = None;
        extraction.salt_text = Some(Vec::new());
        extraction.strengths.clear();
        extraction.confidence = 0.0;
    }
    if extraction.is_cut_or_partial {
        if extraction.quality_issue == "none" {
            extraction.quality_issue = "cut_off".to_string();
        }
        extraction.confidence = extraction.confidence.min(0.5);
    }
    extraction
}

/// ISO code -> language name used in translation prompts.
pub fn language_name(lang: &str) -> Option<&'static str> {
    match lang {
        "en" => Some("English"),
        "hi" => Some("Hindi"),
        "ta" => Some("Tamil"),
        "te" => Some("Telugu"),
        "mr" => Some("Marathi"),
        "bn" => Some("Bengali"),
        "kn" => Some("Kannada"),
        _ => None,
    }
}

pub(crate) fn retry_secs(body: &str, header: Option<&str>) -> u64 {
    if let Some(value) = header {
        let digits: String = value.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(secs) = digits.parse::<u64>() {
            return secs;
        }
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(body) {
        if let Some(details) = value
            .get("error")
            .and_then(|error| error.get("details"))
            .and_then(serde_json::Value::as_array)
        {
            for detail in details {
                if let Some(delay) = detail.get("retryDelay").and_then(serde_json::Value::as_str) {
                    let digits: String =
                        delay.chars().take_while(|c| c.is_ascii_digit()).collect();
                    if let Ok(secs) = digits.parse::<u64>() {
                        return secs;
                    }
                }
            }
        }
    }
    60
}

pub(crate) async fn classify_error(response: reqwest::Response) -> ProviderError {
    let retry_header = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let status = response.status().as_u16();
    let body = response.text().await.unwrap_or_default();
    if status == 429 {
        return ProviderError::RateLimited {
            retry_after_secs: retry_secs(&body, retry_header.as_deref()),
        };
    }
    if status == 401 || status == 403 {
        return ProviderError::Auth(status);
    }
    ProviderError::Http(status, body)
}

pub(crate) fn network_error(error: reqwest::Error) -> ProviderError {
    ProviderError::Network(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gemini_first_route_is_gemini_then_all_four_zen_models() {
        let config = RouterConfig::gemini_first(Some("g".into()), Some("z".into()));
        let models: Vec<&str> = config.route_order.iter().map(|t| t.model.as_str()).collect();
        assert_eq!(
            models,
            vec![
                "gemini-3.5-flash-lite",
                "deepseek-v4.1-flash-free",
                "hy4-flash-free",
                "nemotron-3.5-super-vl-free",
                "mimo-v2.6-flash-free",
            ]
        );
    }

    #[test]
    fn opencode_first_route_starts_with_deepseek() {
        let config = RouterConfig::opencode_first(Some("z".into()), Some("g".into()));
        assert_eq!(config.route_order[0].provider, ProviderKind::OpenCodeZen);
        assert_eq!(config.route_order[0].model, "deepseek-v4.1-flash-free");
        assert_eq!(config.route_order.last().unwrap().provider, ProviderKind::Gemini);
    }

    #[test]
    fn config_round_trips_through_serde() {
        let config = RouterConfig::gemini_first(Some("g".into()), None);
        let json = serde_json::to_string(&config).unwrap();
        let loaded: RouterConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded, config);
    }

    #[test]
    fn cut_flag_lowers_quality_and_confidence() {
        let extraction = StripExtraction {
            brand_text: Some("Telma".into()),
            composition_text: None,
            quality_issue: "none".into(),
            confidence: 0.9,
            is_cut_or_partial: true,
            salt_text: None,
            strengths: Vec::new(),
        };
        let normalized = normalize_extraction(extraction);
        assert_eq!(normalized.quality_issue, "cut_off");
        assert!(normalized.confidence <= 0.5);
    }

    #[test]
    fn supported_languages() {
        for lang in ["en", "hi", "ta", "te", "mr", "bn", "kn"] {
            assert!(language_name(lang).is_some());
        }
        assert!(language_name("gu").is_none());
    }
}
