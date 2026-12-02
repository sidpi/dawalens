//! Deterministic submission payload for the `dawalens-db` repository.
//!
//! A mobile scan that is missing, blurry or misread can be turned into a JSON
//! file (`data/submissions/<slug>.json`), one `custom_overrides.csv` row and a
//! plain-text summary — plus a pre-filled GitHub "new file" URL. Nothing here
//! touches a database, a network or a photo: the caller provides the draft.

use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::normalizer::{canonical_salt, release_type};
use crate::MatcherError;

pub const SCHEMA_VERSION: u8 = 1;
pub const SUBMISSION_DIR: &str = "data/submissions";
pub const DEFAULT_SOURCE_NOTE: &str = "submitted_from_dawalens_mobile";

/// Column order of `data/custom_overrides.csv` in `dawalens-db`.
pub const CSV_COLUMNS: &str = "brand_name,raw_composition,canonical_salt_key,release_type,\
dosage_form,manufacturer,pack_size,price_inr,plain_category,common_use_en,source_note,submitted_at";

/// Values the release-type selector offers (the normalizer default is IR).
pub const RELEASE_TYPES: &[&str] = &["IR", "SR", "ER", "XR", "CR", "XL", "DT", "MD"];

/// Plain-language categories the sheet offers.
pub const PLAIN_CATEGORIES: &[&str] = &[
    "Fever / Pain",
    "Blood Pressure (BP)",
    "Sugar (Diabetes)",
    "Acidity / Gas",
    "Cholesterol",
    "Thyroid",
    "Allergy / Cold",
    "Antibiotic (Infection)",
    "Vitamin / Supplement",
    "Heart / Blood Thinner",
    "General Medicine",
];

/// A GitHub "new file" URL longer than this is trimmed to the filename only;
/// browsers and GitHub both truncate request lines well below 8 KB.
const MAX_GITHUB_URL_LEN: usize = 7000;

/// One medicine row as it lands in `dawalens-db`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MedicineSubmission {
    pub schema_version: u8,
    pub brand_name: String,
    pub raw_composition: String,
    pub canonical_salt_key: String,
    pub release_type: String,
    pub dosage_form: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manufacturer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pack_size: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_inr: Option<f64>,
    pub plain_category: String,
    pub common_use_en: String,
    pub source_note: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_extraction: Option<Value>,
    pub submitted_at: String,
}

/// What the form (or a vision pass) hands to the formatter. Every text field is
/// optional so a half-read strip still produces a usable file.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SubmissionDraft {
    pub brand_name: String,
    pub raw_composition: String,
    /// Empty means "derive it from the printed text".
    #[serde(default)]
    pub release_type: String,
    #[serde(default)]
    pub dosage_form: String,
    #[serde(default)]
    pub manufacturer: Option<String>,
    #[serde(default)]
    pub pack_size: Option<String>,
    #[serde(default)]
    pub price_inr: Option<f64>,
    #[serde(default)]
    pub plain_category: String,
    #[serde(default)]
    pub common_use_en: String,
    #[serde(default)]
    pub source_note: String,
    /// Raw `StripExtraction` JSON kept for audit in the pull request.
    #[serde(default)]
    pub original_extraction: Option<Value>,
    /// RFC3339 UTC; the formatter stamps "now" when it is absent.
    #[serde(default)]
    pub submitted_at: Option<String>,
    /// Set by the mobile command when the form was filled from a photo.
    #[serde(default)]
    pub vision_assisted: bool,
}

/// Everything a manual upload needs: both file bodies, the CSV row and a
/// browser URL that pre-fills GitHub's "create new file" page.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SubmissionArtifacts {
    pub submission: MedicineSubmission,
    pub filename: String,
    pub repo_path: String,
    pub json_content: String,
    pub header_row: String,
    pub csv_row: String,
    pub text_summary: String,
    pub github_new_file_url: String,
    /// False when the JSON was too large to embed in the URL.
    pub github_url_embedded: bool,
}

fn trimmed(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// Lowercase, hyphen-separated, ASCII-only slug for a brand name.
pub fn slugify_brand(brand: &str) -> String {
    let mut slug = String::new();
    for ch in brand.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');
    // Keep paths short enough for Windows/GitHub while staying readable.
    let slug: String = slug.chars().take(48).collect();
    let slug = slug.trim_end_matches('-').to_string();
    if slug.is_empty() {
        "medicine".to_string()
    } else {
        slug
    }
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    // Howard Hinnant's days -> civil date algorithm (proleptic Gregorian).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (year + i64::from(month <= 2), month as u32, day as u32)
}

/// `2026-12-02T09:14:00Z` without pulling in a date crate.
pub fn rfc3339_utc(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let secs_of_day = unix_secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        secs_of_day / 3600,
        (secs_of_day % 3600) / 60,
        secs_of_day % 60
    )
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn percent_encode(value: &str, keep_slash: bool) -> String {
    let mut out = String::with_capacity(value.len() * 2);
    for byte in value.bytes() {
        let literal = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'.' | b'~')
            || (keep_slash && byte == b'/');
        if literal {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// One CSV field, quoted only when it has to be (comma, quote, newline).
pub fn csv_field(value: &str) -> String {
    let needs_quotes = value.contains([',', '"', '\n', '\r'])
        || value.starts_with(' ')
        || value.ends_with(' ');
    if needs_quotes {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn normalised_release(draft: &SubmissionDraft, printed: &str) -> String {
    let explicit = draft.release_type.trim().to_uppercase();
    if RELEASE_TYPES.contains(&explicit.as_str()) {
        explicit
    } else {
        release_type(printed)
    }
}

fn normalised_form(draft: &SubmissionDraft) -> String {
    let form = draft.dosage_form.trim().to_lowercase();
    if form.is_empty() {
        "tablet".to_string()
    } else {
        form
    }
}

/// Turn an edited (or vision-prefilled) draft into every artifact a submission
/// needs. Fails only when the brand or the salt text is missing.
pub fn build_submission_artifacts(
    mut draft: SubmissionDraft,
    db_repo: &str,
) -> Result<SubmissionArtifacts, MatcherError> {
    draft.brand_name = draft.brand_name.trim().to_string();
    draft.raw_composition = draft.raw_composition.trim().to_string();
    if draft.brand_name.is_empty() {
        return Err(MatcherError::InvalidSubmission(
            "Brand name is required.".to_string(),
        ));
    }
    if draft.raw_composition.is_empty() {
        return Err(MatcherError::InvalidSubmission(
            "Active salt and strength is required.".to_string(),
        ));
    }

    let canonical_salt_key = canonical_salt(&draft.raw_composition);
    if canonical_salt_key.is_empty() {
        return Err(MatcherError::InvalidSubmission(
            "Could not read any active salt from the composition.".to_string(),
        ));
    }

    let printed = format!("{} {}", draft.brand_name, draft.raw_composition);
    let submitted_at = draft
        .submitted_at
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| rfc3339_utc(now_secs()));
    let source_note = {
        let note = draft.source_note.trim();
        if note.is_empty() {
            DEFAULT_SOURCE_NOTE.to_string()
        } else {
            note.to_string()
        }
    };

    let submission = MedicineSubmission {
        schema_version: SCHEMA_VERSION,
        brand_name: draft.brand_name.clone(),
        raw_composition: draft.raw_composition.clone(),
        canonical_salt_key,
        release_type: normalised_release(&draft, &printed),
        dosage_form: normalised_form(&draft),
        manufacturer: trimmed(&draft.manufacturer),
        pack_size: trimmed(&draft.pack_size),
        price_inr: draft.price_inr.filter(|price| *price >= 0.0),
        plain_category: draft.plain_category.trim().to_string(),
        common_use_en: draft.common_use_en.trim().to_string(),
        source_note,
        original_extraction: draft.original_extraction.clone(),
        submitted_at,
    };

    let filename = format!("{}-{}.json", slugify_brand(&submission.brand_name), now_secs());
    let repo_path = format!("{SUBMISSION_DIR}/{filename}");
    let json_content = serde_json::to_string_pretty(&submission)
        .map_err(|error| MatcherError::InvalidSubmission(error.to_string()))?;

    let optional = |value: &Option<String>| value.clone().unwrap_or_default();
    let csv_row = [
        csv_field(&submission.brand_name),
        csv_field(&submission.raw_composition),
        csv_field(&submission.canonical_salt_key),
        csv_field(&submission.release_type),
        csv_field(&submission.dosage_form),
        csv_field(&optional(&submission.manufacturer)),
        csv_field(&optional(&submission.pack_size)),
        submission
            .price_inr
            .map(|price| format!("{price:.2}"))
            .unwrap_or_default(),
        csv_field(&submission.plain_category),
        csv_field(&submission.common_use_en),
        csv_field(&submission.source_note),
        csv_field(&submission.submitted_at),
    ]
    .join(",");

    let text_summary = format!(
        "DawaLens medicine submission\n\
         ============================\n\
         Brand name: {}\n\
         Active salt and strength: {}\n\
         Canonical salt key: {}\n\
         Release type: {}\n\
         Dosage form: {}\n\
         Manufacturer: {}\n\
         Pack size: {}\n\
         Price (INR): {}\n\
         Category: {}\n\
         Plain-language use: {}\n\
         Source: {}\n\
         Submitted at: {}\n\
         \n\
         Save the JSON below as {repo_path}\n\
         \n\
         CSV row for data/custom_overrides.csv\n\
         -------------------------------------\n\
         {CSV_COLUMNS}\n\
         {csv_row}\n\
         \n\
         Manual upload: open https://github.com/{db_repo}/new/main and create the file\n\
         under {SUBMISSION_DIR}.\n",
        submission.brand_name,
        submission.raw_composition,
        submission.canonical_salt_key,
        submission.release_type,
        submission.dosage_form,
        submission.manufacturer.as_deref().unwrap_or("-"),
        submission.pack_size.as_deref().unwrap_or("-"),
        submission
            .price_inr
            .map(|price| format!("{price:.2}"))
            .unwrap_or_else(|| "-".to_string()),
        submission.plain_category,
        submission.common_use_en,
        submission.source_note,
        submission.submitted_at,
    );

    let base_url = format!("https://github.com/{db_repo}/new/main");
    let filename_param = percent_encode(&repo_path, true);
    let with_value = format!(
        "{base_url}?filename={filename_param}&value={}",
        percent_encode(&json_content, false)
    );
    let github_url_embedded = with_value.chars().count() <= MAX_GITHUB_URL_LEN;
    let github_new_file_url = if github_url_embedded {
        with_value
    } else {
        format!("{base_url}?filename={filename_param}")
    };

    Ok(SubmissionArtifacts {
        submission,
        filename,
        repo_path,
        json_content,
        header_row: CSV_COLUMNS.to_string(),
        csv_row,
        text_summary,
        github_new_file_url,
        github_url_embedded,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_draft() -> SubmissionDraft {
        SubmissionDraft {
            brand_name: "  Sumo Tablet ".to_string(),
            raw_composition: "Nimesulide 100mg + Paracetamol 325mg".to_string(),
            release_type: "".to_string(),
            dosage_form: "Tablet".to_string(),
            manufacturer: Some("   ".to_string()),
            pack_size: Some("15 tablets".to_string()),
            price_inr: Some(42.5),
            plain_category: "Fever / Pain".to_string(),
            common_use_en: "Relieves fever, body pain and inflammation.".to_string(),
            source_note: "".to_string(),
            original_extraction: None,
            submitted_at: Some("2026-12-02T09:14:00Z".to_string()),
            vision_assisted: true,
        }
    }

    #[test]
    fn test_submission_generates_valid_json_and_csv() {
        let artifacts = build_submission_artifacts(sample_draft(), "sidpi/dawalens-db").unwrap();
        assert_eq!(
            artifacts.submission.canonical_salt_key,
            "nimesulide100mg+paracetamol325mg"
        );
        assert_eq!(artifacts.submission.release_type, "IR");
        assert_eq!(artifacts.submission.dosage_form, "tablet");
        assert_eq!(artifacts.submission.brand_name, "Sumo Tablet");
        // Blank optional text is dropped rather than written as an empty string.
        assert_eq!(artifacts.submission.manufacturer, None);
        assert_eq!(
            artifacts.submission.source_note,
            DEFAULT_SOURCE_NOTE.to_string()
        );

        assert!(artifacts.filename.starts_with("sumo-tablet-"));
        assert!(artifacts.filename.ends_with(".json"));
        assert!(!artifacts.filename.contains(' '));
        assert_eq!(
            artifacts.repo_path,
            format!("data/submissions/{}", artifacts.filename)
        );

        let parsed: MedicineSubmission = serde_json::from_str(&artifacts.json_content).unwrap();
        assert_eq!(parsed, artifacts.submission);
        assert_eq!(parsed.schema_version, SCHEMA_VERSION);
        // `None` optionals stay out of the file instead of becoming null.
        assert!(!artifacts.json_content.contains("manufacturer"));

        // A comma inside the plain-language use must be quoted, not split.
        assert!(artifacts
            .csv_row
            .contains("\"Relieves fever, body pain and inflammation.\""));
        assert_eq!(artifacts.csv_row.matches('"').count() % 2, 0);
        assert_eq!(artifacts.csv_row.split(',').count() > 6, true);
        assert!(artifacts.text_summary.contains(&artifacts.csv_row));
        assert!(artifacts.header_row.starts_with("brand_name,raw_composition"));
    }

    #[test]
    fn test_github_new_file_url_encoding() {
        let artifacts = build_submission_artifacts(sample_draft(), "sidpi/dawalens-db").unwrap();
        assert!(artifacts.github_new_file_url.starts_with(
            "https://github.com/sidpi/dawalens-db/new/main?filename=data/submissions/sumo-tablet-"
        ));
        // Slashes stay readable in the filename, spaces/braces are encoded.
        assert!(!artifacts.github_new_file_url.contains(' '));
        assert!(artifacts.github_new_file_url.contains("%7B"));
        assert!(artifacts.github_new_file_url.contains("value="));
        assert!(artifacts.github_url_embedded);
        assert!(artifacts
            .github_new_file_url
            .contains("%22brand_name%22"));
    }

    #[test]
    fn oversized_payload_drops_the_embedded_value() {
        let mut draft = sample_draft();
        draft.common_use_en = "प".repeat(4000);
        let artifacts = build_submission_artifacts(draft, "sidpi/dawalens-db").unwrap();
        assert!(!artifacts.github_url_embedded);
        assert!(!artifacts.github_new_file_url.contains("value="));
        assert!(artifacts.github_new_file_url.contains("filename=data/submissions/"));
        // The JSON itself is never truncated.
        assert!(artifacts.json_content.contains("प"));
    }

    #[test]
    fn missing_brand_or_salt_is_a_clean_error() {
        let mut draft = sample_draft();
        draft.brand_name = "   ".to_string();
        assert!(matches!(
            build_submission_artifacts(draft, "sidpi/dawalens-db"),
            Err(MatcherError::InvalidSubmission(_))
        ));

        let mut draft = sample_draft();
        draft.raw_composition = "".to_string();
        assert!(matches!(
            build_submission_artifacts(draft, "sidpi/dawalens-db"),
            Err(MatcherError::InvalidSubmission(_))
        ));
    }

    #[test]
    fn release_marker_is_derived_when_not_selected() {
        let mut draft = sample_draft();
        draft.raw_composition = "Metformin HCl 500mg SR".to_string();
        let artifacts = build_submission_artifacts(draft, "sidpi/dawalens-db").unwrap();
        assert_eq!(artifacts.submission.release_type, "SR");
    }

    #[test]
    fn timestamps_are_rfc3339_utc() {
        assert_eq!(rfc3339_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339_utc(1_767_000_000), "2025-12-29T09:20:00Z");
        let derived = rfc3339_utc(1_733_145_000);
        assert!(derived.starts_with("2024-12-"));
        assert!(derived.ends_with('Z'));
    }
}
