//! Google AI Studio provider (gemini-3.5-flash-lite).

use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{
    classify_error, language_name, network_error, normalize_extraction, ProviderError,
    VisionProvider, MEDICAL_EXTRACTION_PROMPT,
};
use crate::image_prep::PreparedImage;
use crate::json_guard::parse_extraction;
use crate::{LocalizedSummary, StripExtraction};

const ENDPOINT: &str =
    "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent";

#[derive(Deserialize)]
struct GeminiResponse {
    candidates: Vec<GeminiCandidate>,
}

#[derive(Deserialize)]
struct GeminiCandidate {
    content: GeminiContent,
}

#[derive(Deserialize)]
struct GeminiContent {
    parts: Vec<GeminiPart>,
}

#[derive(Deserialize)]
struct GeminiPart {
    text: Option<String>,
}

pub struct GeminiProvider {
    http: reqwest::Client,
    api_key: String,
}

fn extraction_request(images: &[PreparedImage]) -> Value {
    let mut parts: Vec<Value> = images
        .iter()
        .map(|image| {
            json!({
                "inline_data": { "mime_type": "image/jpeg", "data": image.base64 }
            })
        })
        .collect();
    parts.push(json!({ "text": MEDICAL_EXTRACTION_PROMPT }));

    json!({
        "contents": [{ "role": "user", "parts": parts }],
        "generationConfig": {
            "thinkingConfig": { "thinkingLevel": "LOW" },
            // REST enum name; plain "HIGH" is rejected with HTTP 400.
            "mediaResolution": "MEDIA_RESOLUTION_HIGH",
            "responseMimeType": "application/json",
            "responseSchema": {
                "type": "OBJECT",
                "properties": {
                    "brand_text": { "type": "STRING", "nullable": true },
                    "composition_text": { "type": "STRING", "nullable": true },
                    "salt_text": { "type": "ARRAY", "items": { "type": "STRING" } },
                    "strengths": { "type": "ARRAY", "items": { "type": "STRING" } },
                    "quality_issue": { "type": "STRING" },
                    "confidence": { "type": "NUMBER" },
                    "is_cut_or_partial": { "type": "BOOLEAN" }
                },
                "required": [
                    "brand_text", "composition_text", "salt_text", "strengths",
                    "quality_issue", "confidence", "is_cut_or_partial"
                ]
            }
        }
    })
}

fn translation_request(category: &str, use_en: &str, target_lang: &str, language: &str) -> Value {
    let prompt = format!(
        "Translate this plain-language medicine purpose into {language}. Keep it to 1-2 short sentences for an elderly reader. Do not add, change, or repeat any drug name, salt, strength, release type, or price.\nCategory: {category}\nPurpose: {use_en}"
    );
    let _ = target_lang; // already validated by the caller
    json!({
        "contents": [{ "role": "user", "parts": [{ "text": prompt }] }],
        "generationConfig": {
            "thinkingConfig": { "thinkingLevel": "MINIMAL" }
        }
    })
}

impl GeminiProvider {
    pub fn new(api_key: String, timeout_secs: u64) -> Result<Self, ProviderError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(timeout_secs))
            .build()
            .map_err(network_error)?;
        Ok(Self { http, api_key })
    }

    async fn generate(&self, model: &str, body: Value) -> Result<String, ProviderError> {
        let url = ENDPOINT.replace("{model}", model);
        let response = self
            .http
            .post(url)
            .header("x-goog-api-key", &self.api_key)
            .json(&body)
            .send()
            .await
            .map_err(network_error)?;
        if !response.status().is_success() {
            return Err(classify_error(response).await);
        }
        let parsed: GeminiResponse = response
            .json()
            .await
            .map_err(|error| ProviderError::Parse(error.to_string()))?;
        parsed
            .candidates
            .first()
            .and_then(|candidate| candidate.content.parts.first())
            .and_then(|part| part.text.clone())
            .ok_or_else(|| ProviderError::Parse("Gemini returned no text part".to_string()))
    }
}

#[async_trait]
impl VisionProvider for GeminiProvider {
    async fn extract_strip(
        &self,
        prepared_images: &[PreparedImage],
        model: &str,
    ) -> Result<StripExtraction, ProviderError> {
        let text = self
            .generate(model, extraction_request(prepared_images))
            .await?;
        let extraction = parse_extraction(&text).map_err(ProviderError::Parse)?;
        Ok(normalize_extraction(extraction))
    }

    async fn translate_summary(
        &self,
        category: &str,
        use_en: &str,
        target_lang: &str,
        model: &str,
    ) -> Result<LocalizedSummary, ProviderError> {
        let language = language_name(target_lang)
            .ok_or_else(|| ProviderError::Parse(format!("unsupported language: {target_lang}")))?;
        let text = self
            .generate(
                model,
                translation_request(category, use_en, target_lang, language),
            )
            .await?;
        Ok(LocalizedSummary {
            text: text.trim().to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> PreparedImage {
        PreparedImage {
            jpeg_bytes: vec![1, 2, 3],
            base64: "AQID".to_string(),
            width: 1400,
            height: 933,
        }
    }

    #[test]
    fn vision_request_follows_strict_rules() {
        let request = extraction_request(std::slice::from_ref(&image()));
        let config = &request["generationConfig"];
        assert_eq!(config["thinkingConfig"]["thinkingLevel"], "LOW");
        assert_eq!(config["mediaResolution"], "MEDIA_RESOLUTION_HIGH");
        assert_eq!(config["responseMimeType"], "application/json");
        assert!(config["responseSchema"]["required"].as_array().unwrap().len() >= 5);
        let encoded = request.to_string();
        assert!(!encoded.contains("thinkingBudget"));
        assert!(!encoded.contains("frequencyPenalty"));
        assert!(!encoded.contains("presencePenalty"));
    }

    #[test]
    fn translation_request_uses_minimal_thinking() {
        let request = translation_request("Blood Pressure (BP)", "High blood pressure", "hi", "Hindi");
        assert_eq!(
            request["generationConfig"]["thinkingConfig"]["thinkingLevel"],
            "MINIMAL"
        );
        assert!(request["generationConfig"]["responseMimeType"].is_null());
    }
}
