//! Defensive JSON parsing shared by every vision provider.

use crate::StripExtraction;

pub fn strip_fences(text: &str) -> &str {
    let text = text.trim();
    let text = text
        .strip_prefix("```json")
        .or_else(|| text.strip_prefix("```"))
        .unwrap_or(text);
    let text = text.trim_start_matches(|ch: char| ch.is_whitespace());
    let text = text.strip_suffix("```").unwrap_or(text);
    text.trim()
}

/// Outermost balanced JSON object, ignoring braces inside quoted strings.
pub fn extract_json_object(text: &str) -> Option<&str> {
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

pub fn parse_extraction(text: &str) -> Result<StripExtraction, String> {
    let object = extract_json_object(strip_fences(text))
        .ok_or_else(|| "no JSON object in model response".to_string())?;
    serde_json::from_str(object).map_err(|error| format!("invalid extraction JSON: {error}"))
}

/// Translation responses are plain text, optionally wrapped in fences or JSON.
pub fn parse_summary(text: &str) -> String {
    let cleaned = strip_fences(text);
    if let Some(object) = extract_json_object(cleaned) {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(object) {
            if let Some(summary) = value.get("text").and_then(serde_json::Value::as_str) {
                return summary.to_string();
            }
        }
    }
    cleaned.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_fences_and_braces_inside_strings() {
        let text = "```json\n{\"brand_text\":\"Sumo\",\"composition_text\":\"Nimesulide 100mg + Paracetamol 325mg\",\"quality_issue\":\"none\",\"confidence\":0.95,\"is_cut_or_partial\":false,\"salt_text\":[\"Nimesulide 100mg\",\"Paracetamol 325mg\"],\"strengths\":[\"100mg\",\"325mg\"]}\n```";
        let extraction = parse_extraction(text).unwrap();
        assert_eq!(extraction.brand_text.as_deref(), Some("Sumo"));
        assert_eq!(extraction.salt_text.unwrap().len(), 2);
    }
}
