//! OpenCode Zen provider (OpenAI-compatible chat completions, free VLMs).

use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{
    classify_error, language_name, network_error, normalize_extraction, ProviderError,
    VisionProvider, MEDICAL_EXTRACTION_PROMPT,
};
use crate::image_prep::PreparedImage;
use crate::{LocalizedSummary, StripExtraction};

const EXTRACTION_SCHEMA: &str = r#"{"type":"object","properties":{"brand_text":{"type":["string","null"]},"composition_text":{"type":["string","null"]},"quality_issue":{"type":"string"},"confidence":{"type":"number"},"is_cut_or_partial":{"type":"boolean"}},"required":["brand_text","composition_text","quality_issue","confidence","is_cut_or_partial"]}"#;

#[derive(Deserialize)]
struct ChatResponse {
    choices: Vec<ChatChoice>,
}

#[derive(Deserialize)]
struct ChatChoice {
    message: ChatMessage,
}

#[derive(Deserialize)]
struct ChatMessage {
    content: Option<String>,
    #[serde(default)]
    #[allow(dead_code)] // deliberately ignored: only message.content is medical evidence
    reasoning_content: Option<String>,
}

fn strip_fences(text: &str) -> &str {
    let text = text.trim();
    let text = text
        .strip_prefix("```json")
        .or_else(|| text.strip_prefix("```"))
        .unwrap_or(text);
    let text = text.trim_start_matches(|c: char| c.is_whitespace());
    let text = text.strip_suffix("```").unwrap_or(text);
    text.trim()
}

/// Outermost balanced JSON object, ignoring braces inside quoted strings.
pub(crate) fn extract_json_object(text: &str) -> Option<&str> {
    let mut start: Option<usize> = None;
    let mut depth = 0_i32;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, ch) in text.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => {
                if start.is_none() {
                    start = Some(offset);
                }
                depth += 1;
            }
            '}' => {
                if start.is_some() {
                    depth -= 1;
                    if depth == 0 {
                        return Some(&text[start.unwrap()..offset + 1]);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

pub(crate) fn extraction_from_chat(body: &str) -> Result<StripExtraction, ProviderError> {
    let response: ChatResponse =
        serde_json::from_str(body).map_err(|error| ProviderError::Parse(error.to_string()))?;
    let content = response
        .choices
        .first()
        .and_then(|choice| choice.message.content.as_deref())
        .ok_or_else(|| ProviderError::Parse("Zen returned no message content".to_string()))?;
    let json = extract_json_object(strip_fences(content))
        .ok_or_else(|| ProviderError::Parse("no JSON object in Zen content".to_string()))?;
    let extraction: StripExtraction = serde_json::from_str(json)
        .map_err(|error| ProviderError::Parse(format!("invalid extraction JSON: {error}")))?;
    Ok(normalize_extraction(extraction))
}

pub(crate) fn summary_from_chat(body: &str) -> Result<LocalizedSummary, ProviderError> {
    let response: ChatResponse =
        serde_json::from_str(body).map_err(|error| ProviderError::Parse(error.to_string()))?;
    let content = response
        .choices
        .first()
        .and_then(|choice| choice.message.content.as_deref())
        .ok_or_else(|| ProviderError::Parse("Zen returned no message content".to_string()))?;
    let cleaned = strip_fences(content);
    if let Some(object) = extract_json_object(cleaned) {
        if let Ok(value) = serde_json::from_str::<Value>(object) {
            if let Some(text) = value.get("text").and_then(Value::as_str) {
                return Ok(LocalizedSummary {
                    text: text.to_string(),
                });
            }
        }
    }
    Ok(LocalizedSummary {
        text: cleaned.to_string(),
    })
}

fn extraction_request(images: &[PreparedImage], model: &str) -> Value {
    let mut user_parts: Vec<Value> = vec![json!({ "type": "text", "text": "Read the medicine strip image(s) and return the extraction JSON." })];
    for image in images {
        user_parts.push(json!({
            "type": "image_url",
            "image_url": { "url": image.data_url(), "detail": "high" }
        }));
    }
    let system = format!(
        "{MEDICAL_EXTRACTION_PROMPT}\nReturn a JSON object matching this exact schema: {EXTRACTION_SCHEMA}"
    );
    json!({
        "model": model,
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": user_parts }
        ],
        "response_format": { "type": "json_object" }
    })
}

fn translation_request(category: &str, use_en: &str, language: &str, model: &str) -> Value {
    json!({
        "model": model,
        "messages": [
            {
                "role": "system",
                "content": format!("Translate only the supplied plain-language medicine purpose into {language}. Keep it to 1-2 short sentences for an elderly reader. Never add, change, or repeat any drug name, salt, strength, release type, or price.")
            },
            {
                "role": "user",
                "content": format!("Category: {category}\nPurpose: {use_en}")
            }
        ]
    })
}

pub struct OpenCodeZenProvider {
    http: reqwest::Client,
    api_key: String,
    base_url: String,
}

impl OpenCodeZenProvider {
    pub fn new(api_key: String, base_url: String, timeout_secs: u64) -> Result<Self, ProviderError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(timeout_secs))
            .build()
            .map_err(network_error)?;
        Ok(Self {
            http,
            api_key,
            base_url: base_url.trim_end_matches('/').to_string(),
        })
    }

    async fn chat(&self, body: Value) -> Result<String, ProviderError> {
        let url = format!("{}/chat/completions", self.base_url);
        let response = self
            .http
            .post(url)
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .map_err(network_error)?;
        if !response.status().is_success() {
            return Err(classify_error(response).await);
        }
        let parsed: ChatResponse = response
            .json()
            .await
            .map_err(|error| ProviderError::Parse(error.to_string()))?;
        parsed
            .choices
            .first()
            .and_then(|choice| choice.message.content.clone())
            .ok_or_else(|| ProviderError::Parse("Zen returned no message content".to_string()))
    }
}

#[async_trait]
impl VisionProvider for OpenCodeZenProvider {
    async fn extract_strip(
        &self,
        prepared_images: &[PreparedImage],
        model: &str,
    ) -> Result<StripExtraction, ProviderError> {
        let body = self.chat(extraction_request(prepared_images, model)).await?;
        extraction_from_chat(&body)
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
        let body = self.chat(translation_request(category, use_en, language, model)).await?;
        summary_from_chat(&body)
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
    fn parser_ignores_reasoning_content_and_fences() {
        let body = json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "reasoning_content": "ignore me { \"brand_text\": \"WRONG\" }",
                    "content": "```json\n{\"brand_text\":\"Telma 40\",\"composition_text\":\"Telmisartan 40mg\",\"quality_issue\":\"none\",\"confidence\":0.9,\"is_cut_or_partial\":false}\n```"
                }
            }]
        })
        .to_string();
        let extraction = extraction_from_chat(&body).unwrap();
        assert_eq!(extraction.brand_text.as_deref(), Some("Telma 40"));
        assert!(!extraction.is_cut_or_partial);
    }

    #[test]
    fn parser_handles_braces_inside_strings() {
        let text = "note \"a { b } string\" then {\"brand_text\":\"H\",\"composition_text\":null,\"quality_issue\":\"cut_off\",\"confidence\":0.4,\"is_cut_or_partial\":true}";
        let object = extract_json_object(text).unwrap();
        assert!(object.starts_with("{\"brand_text\""));
        assert!(object.ends_with('}'));
    }

    #[test]
    fn vision_request_uses_json_mode_and_high_detail_images() {
        let request = extraction_request(std::slice::from_ref(&image()), "deepseek-v4.1-flash-free");
        assert_eq!(request["response_format"]["type"], "json_object");
        assert_eq!(request["model"], "deepseek-v4.1-flash-free");
        let user = request["messages"][1]["content"].as_array().unwrap();
        assert_eq!(user[1]["type"], "image_url");
        assert_eq!(user[1]["image_url"]["detail"], "high");
        assert!(user[1]["image_url"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/jpeg;base64,"));
        let system = request["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("\"is_cut_or_partial\""));
        assert!(!system.to_string().contains("frequencyPenalty"));
    }
}
