//! Missing/misread strip submissions: draft from a scan, export JSON/TXT, or
//! open a GitHub pull request against the `dawalens-db` repository.
//!
//! No token is ever compiled in: the optional fine-grained PAT lives only in
//! `tauri-plugin-store` (`settings.json`) and is sent to GitHub over rustls.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine;
use core_matcher::submission::{
    build_submission_artifacts, SubmissionArtifacts, SubmissionDraft, DEFAULT_SOURCE_NOTE,
};
use core_matcher::{ProviderRouter, StripExtraction};
use serde::Serialize;
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_store::StoreExt;

use crate::commands::router_config;

const STORE_PATH: &str = "settings.json";
const DB_REPO_KEY: &str = "db_repo";
const GITHUB_PAT_KEY: &str = "github_pat";
const PLACEHOLDER: &str = "YOUR_GITHUB_USERNAME";
const USER_AGENT: &str = "DawaLens-Mobile/1.0";

pub const NO_TOKEN_MESSAGE: &str =
    "No GitHub token configured — use Export File or Open in GitHub Browser instead";

pub const DEFAULT_DB_REPO: &str = match option_env!("DAWALENS_DB_REPO") {
    Some(repo) => repo,
    None => "sidpi/dawalens-db",
};

#[derive(Debug, Clone, Serialize)]
pub struct SubmissionSettings {
    pub db_repo: String,
    pub github_pat: Option<String>,
    pub saved_count: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportedSubmission {
    pub file_path: String,
    pub filename: String,
    pub json_content: String,
    pub csv_row: String,
    pub text_summary: String,
    pub github_new_file_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CreatedPrResult {
    pub pr_url: String,
    pub pr_number: u64,
    pub branch_name: String,
    pub file_path: String,
}

fn setting_string(store: &tauri_plugin_store::Store<tauri::Wry>, key: &str) -> Option<String> {
    store
        .get(key)
        .and_then(|value| value.as_str().map(str::to_string))
        .filter(|value| !value.is_empty())
}

/// `owner/repo` only: GitHub paths and branch names are built from it.
pub fn valid_repo(repo: &str) -> bool {
    let mut parts = repo.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let ok = |part: &str| {
        !part.is_empty()
            && part.len() <= 100
            && part
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    };
    ok(owner) && ok(name) && !repo.contains("..")
}

pub fn resolve_db_repo(raw: &str) -> String {
    let value = raw.trim();
    if value.is_empty() || value.contains(PLACEHOLDER) || !valid_repo(value) {
        DEFAULT_DB_REPO.to_string()
    } else {
        value.to_string()
    }
}

pub(crate) fn stored_db_repo(app: &AppHandle) -> Result<String, String> {
    let store = app.store(STORE_PATH).map_err(|error| error.to_string())?;
    let raw = setting_string(&store, DB_REPO_KEY).unwrap_or_default();
    Ok(resolve_db_repo(&raw))
}

pub(crate) fn stored_github_pat(app: &AppHandle) -> Option<String> {
    let store = app.store(STORE_PATH).ok()?;
    setting_string(&store, GITHUB_PAT_KEY)
}

/// Export and PR paths must never silently fall back to an invented token.
pub(crate) fn require_pat(pat: Option<String>) -> Result<String, String> {
    match pat
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        Some(pat) => Ok(pat),
        None => Err(NO_TOKEN_MESSAGE.to_string()),
    }
}

fn submissions_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?
        .join("submissions");
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    Ok(dir)
}

fn count_saved_files(app: &AppHandle) -> u64 {
    let Ok(dir) = submissions_dir(app) else {
        return 0;
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| {
            entry
                .path()
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| matches!(ext, "json" | "txt" | "csv"))
        })
        .count() as u64
}

#[tauri::command]
pub fn get_submission_settings(app: AppHandle) -> Result<SubmissionSettings, String> {
    Ok(SubmissionSettings {
        db_repo: stored_db_repo(&app)?,
        github_pat: stored_github_pat(&app),
        saved_count: count_saved_files(&app),
    })
}

#[tauri::command]
pub fn set_submission_settings(
    app: AppHandle,
    db_repo: String,
    github_pat: Option<String>,
) -> Result<SubmissionSettings, String> {
    let repo = resolve_db_repo(&db_repo);
    let pat = github_pat
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let store = app.store(STORE_PATH).map_err(|error| error.to_string())?;
    store.set(DB_REPO_KEY, serde_json::json!(repo));
    store.set(
        GITHUB_PAT_KEY,
        match &pat {
            Some(value) => serde_json::json!(value),
            None => serde_json::Value::Null,
        },
    );
    store.save().map_err(|error| error.to_string())?;
    Ok(SubmissionSettings {
        db_repo: repo,
        github_pat: pat,
        saved_count: count_saved_files(&app),
    })
}

#[tauri::command]
pub fn open_external_url(app: AppHandle, url: String) -> Result<(), String> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err("Refusing to open a non-web link.".to_string());
    }
    app.opener()
        .open_url(trimmed.to_string(), None::<&str>)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn preview_submission_artifacts(
    app: AppHandle,
    draft: SubmissionDraft,
) -> Result<SubmissionArtifacts, String> {
    let repo = stored_db_repo(&app)?;
    build_submission_artifacts(draft, &repo).map_err(|error| error.to_string())
}

/* ------------------------------------------------------- draft from scan */

fn draft_from_extraction(extraction: &StripExtraction, vision_assisted: bool) -> SubmissionDraft {
    let brand_name = extraction
        .brand_text
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .to_string();
    let raw_composition = extraction
        .composition_text
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            let salts: Vec<String> = extraction
                .salt_text
                .clone()
                .unwrap_or_default()
                .into_iter()
                .filter(|salt| !salt.trim().is_empty())
                .collect();
            if !salts.is_empty() {
                Some(salts.join(" + "))
            } else if !extraction.strengths.is_empty() {
                Some(extraction.strengths.join(" "))
            } else {
                None
            }
        })
        .unwrap_or_default();
    let printed = format!("{brand_name} {raw_composition}");
    SubmissionDraft {
        brand_name,
        raw_composition,
        release_type: core_matcher::normalizer::release_type(&printed),
        dosage_form: "tablet".to_string(),
        manufacturer: None,
        pack_size: None,
        price_inr: None,
        plain_category: String::new(),
        common_use_en: String::new(),
        source_note: DEFAULT_SOURCE_NOTE.to_string(),
        original_extraction: Some(serde_json::json!(extraction)),
        submitted_at: None,
        vision_assisted,
    }
}

fn empty_draft() -> SubmissionDraft {
    SubmissionDraft {
        source_note: DEFAULT_SOURCE_NOTE.to_string(),
        dosage_form: "tablet".to_string(),
        ..SubmissionDraft::default()
    }
}

fn decode_images(images_base64: &[String]) -> Result<Vec<Vec<u8>>, String> {
    images_base64
        .iter()
        .map(|value| {
            let raw = value.split_once("base64,").map(|(_, rest)| rest).unwrap_or(value);
            base64::engine::general_purpose::STANDARD
                .decode(raw.trim())
                .map_err(|error| error.to_string())
        })
        .collect()
}

/// Pre-fills the submission form from the last extraction. When that is empty
/// (blurry or unreadable strip) an explicit call with photos runs a light
/// transcription pass — it reads visible text only and never touches the DB.
#[tauri::command]
pub async fn draft_submission_from_scan(
    app: AppHandle,
    images_base64: Vec<String>,
    last_extraction: Option<StripExtraction>,
) -> Result<SubmissionDraft, String> {
    if let Some(extraction) = last_extraction {
        if extraction
            .brand_text
            .as_deref()
            .is_some_and(|brand| !brand.trim().is_empty())
            || extraction
                .composition_text
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty())
            || extraction
                .salt_text
                .as_ref()
                .is_some_and(|salts| !salts.is_empty())
        {
            return Ok(draft_from_extraction(&extraction, false));
        }
    }
    if images_base64.is_empty() {
        return Ok(empty_draft());
    }

    let decoded = decode_images(&images_base64)?;
    let prepared = tauri::async_runtime::spawn_blocking(move || {
        decoded
            .iter()
            .map(|bytes| core_matcher::image_prep::prepare(bytes, core_matcher::image_prep::MAX_EDGE))
            .collect::<Result<Vec<_>, _>>()
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())?;

    let store = app.store(STORE_PATH).map_err(|error| error.to_string())?;
    let router = ProviderRouter::new(router_config(&store));
    let (extraction, _) = router
        .extract(&prepared)
        .await
        .map_err(|error| format!("Could not read the photo: {error}"))?;
    Ok(draft_from_extraction(&extraction, true))
}

/* --------------------------------------------------------------- export */

fn format_extension(format: &str) -> Option<&'static str> {
    match format.trim().to_lowercase().as_str() {
        "json" => Some("json"),
        "txt" | "text" => Some("txt"),
        "csv" => Some("csv"),
        _ => None,
    }
}

fn write_export(
    app: &AppHandle,
    draft: SubmissionDraft,
    format: &str,
    include_photo_base64: Option<String>,
) -> Result<ExportedSubmission, String> {
    let extension = format_extension(format)
        .ok_or_else(|| "Choose JSON, TXT or CSV for the saved file.".to_string())?;
    let repo = stored_db_repo(app)?;
    let artifacts = build_submission_artifacts(draft, &repo).map_err(|error| error.to_string())?;

    let dir = submissions_dir(app)?;
    let stem = artifacts.filename.trim_end_matches(".json").to_string();

    let (filename, body) = match extension {
        "json" => (artifacts.filename.clone(), artifacts.json_content.clone()),
        "csv" => (
            format!("{stem}.csv"),
            format!("{}\n{}\n", artifacts.header_row, artifacts.csv_row),
        ),
        _ => (format!("{stem}.txt"), artifacts.text_summary.clone()),
    };
    let path = dir.join(&filename);
    fs::write(&path, &body).map_err(|error| error.to_string())?;

    // A copy in Downloads is nicer to pick from a file manager; on Android the
    // public folder is often unwritable, so this is best-effort only.
    if let Ok(downloads) = app.path().download_dir() {
        let share_dir = downloads.join("DawaLens");
        if fs::create_dir_all(&share_dir).is_ok() {
            let _ = fs::write(share_dir.join(&filename), &body);
        }
    }

    // The strip photo stays local (never uploaded): a JPEG next to the JSON.
    if let Some(photo) = include_photo_base64 {
        let raw = photo
            .split_once("base64,")
            .map(|(_, rest)| rest)
            .unwrap_or(&photo);
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(raw.trim()) {
            let _ = fs::write(dir.join(format!("{stem}.jpg")), bytes);
        }
    }

    Ok(ExportedSubmission {
        file_path: path.to_string_lossy().to_string(),
        filename,
        json_content: artifacts.json_content,
        csv_row: artifacts.csv_row,
        text_summary: artifacts.text_summary,
        github_new_file_url: artifacts.github_new_file_url,
    })
}

#[tauri::command]
pub fn export_submission_files(
    app: AppHandle,
    draft: SubmissionDraft,
    format: String,
    include_photo_base64: Option<String>,
) -> Result<ExportedSubmission, String> {
    write_export(&app, draft, &format, include_photo_base64)
}

/* ------------------------------------------------------- GitHub pull request */

fn github_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|error| error.to_string())
}

async fn github_json(response: reqwest::Response, action: &str) -> Result<serde_json::Value, String> {
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        let message = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|value| {
                value
                    .get("message")
                    .and_then(|message| message.as_str())
                    .map(str::to_string)
            })
            .unwrap_or_default();
        return Err(match status.as_u16() {
            401 | 403 => format!(
                "GitHub rejected the token ({action}): {message}. It needs contents:write and pull_requests:write on this repository."
            ),
            404 => format!("GitHub could not find the repo or branch ({action}): {message}"),
            409 | 422 => format!("GitHub refused to {action}: {message}"),
            code => format!("GitHub could not {action}: HTTP {code} {message}"),
        });
    }
    serde_json::from_str(&text).map_err(|error| format!("GitHub returned unreadable JSON: {error}"))
}

async fn create_pr(
    app: &AppHandle,
    draft: SubmissionDraft,
    pat: &str,
) -> Result<CreatedPrResult, String> {
    let repo = stored_db_repo(app)?;
    let artifacts = build_submission_artifacts(draft, &repo).map_err(|error| error.to_string())?;
    let client = github_client()?;
    let auth = format!("Bearer {pat}");
    let request = |method: reqwest::Method, url: String| {
        client
            .request(method, url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("Authorization", auth.clone())
    };

    let body = github_json(
        request(
            reqwest::Method::GET,
            format!("https://api.github.com/repos/{repo}"),
        )
        .send()
        .await
        .map_err(|error| error.to_string())?,
        "read the repository",
    )
    .await?;
    let default_branch = body
        .get("default_branch")
        .and_then(|value| value.as_str())
        .unwrap_or("main")
        .to_string();

    let body = github_json(
        request(
            reqwest::Method::GET,
            format!("https://api.github.com/repos/{repo}/git/ref/heads/{default_branch}"),
        )
        .send()
        .await
        .map_err(|error| error.to_string())?,
        "read the base branch",
    )
    .await?;
    let base_sha = body
        .get("object")
        .and_then(|object| object.get("sha"))
        .and_then(|sha| sha.as_str())
        .ok_or_else(|| "GitHub did not return the base commit.".to_string())?
        .to_string();

    let branch_name = format!(
        "submission/{}",
        artifacts.filename.trim_end_matches(".json")
    );
    github_json(
        request(
            reqwest::Method::POST,
            format!("https://api.github.com/repos/{repo}/git/refs"),
        )
        .json(&serde_json::json!({
            "ref": format!("refs/heads/{branch_name}"),
            "sha": base_sha,
        }))
        .send()
        .await
        .map_err(|error| error.to_string())?,
        "create the submission branch",
    )
    .await?;

    github_json(
        request(
            reqwest::Method::PUT,
            format!("https://api.github.com/repos/{repo}/contents/{}", artifacts.repo_path),
        )
        .json(&serde_json::json!({
            "message": format!("Add medicine submission: {}", artifacts.submission.brand_name),
            "content": base64::engine::general_purpose::STANDARD.encode(artifacts.json_content.as_bytes()),
            "branch": branch_name,
        }))
        .send()
        .await
        .map_err(|error| error.to_string())?,
        "write the submission file",
    )
    .await?;

    let pull = github_json(
        request(
            reqwest::Method::POST,
            format!("https://api.github.com/repos/{repo}/pulls"),
        )
        .json(&serde_json::json!({
            "title": format!(
                "Add medicine: {} ({})",
                artifacts.submission.brand_name, artifacts.submission.raw_composition
            ),
            "head": branch_name,
            "base": default_branch,
            "body": pr_body(&artifacts),
        }))
        .send()
        .await
        .map_err(|error| error.to_string())?,
        "open the pull request",
    )
    .await?;

    let pr_url = pull
        .get("html_url")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_string();
    let pr_number = pull
        .get("number")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    if pr_url.is_empty() {
        return Err("GitHub opened the branch but returned no pull request URL.".to_string());
    }
    Ok(CreatedPrResult {
        pr_url,
        pr_number,
        branch_name,
        file_path: artifacts.repo_path,
    })
}

fn pr_body(artifacts: &SubmissionArtifacts) -> String {
    let submission = &artifacts.submission;
    format!(
        "Submitted from the DawaLens mobile app after a scan did not match.\n\n\
         | Field | Value |\n\
         | --- | --- |\n\
         | Brand | {brand} |\n\
         | Composition | {composition} |\n\
         | Canonical salt key | `{salt}` |\n\
         | Release | {release} |\n\
         | Form | {form} |\n\
         | Category | {category} |\n\
         | Manufacturer | {manufacturer} |\n\
         | Pack | {pack} |\n\n\
         ```json\n{json}\n```\n\n\
         CSV row for `data/custom_overrides.csv`:\n\n````\n{csv}\n````\n\n\
         The strip photo is not uploaded; only this structured text.\n",
        brand = submission.brand_name,
        composition = submission.raw_composition,
        salt = submission.canonical_salt_key,
        release = submission.release_type,
        form = submission.dosage_form,
        category = submission.plain_category,
        manufacturer = submission.manufacturer.as_deref().unwrap_or("-"),
        pack = submission.pack_size.as_deref().unwrap_or("-"),
        json = artifacts.json_content,
        csv = artifacts.csv_row,
    )
}

#[tauri::command]
pub async fn create_submission_pr(
    app: AppHandle,
    draft: SubmissionDraft,
) -> Result<CreatedPrResult, String> {
    let pat = require_pat(stored_github_pat(&app))?;
    create_pr(&app, draft, &pat).await
}

/// Files saved under `<app_data>/submissions`, for the Settings counter.
#[tauri::command]
pub fn count_saved_submissions(app: AppHandle) -> u64 {
    count_saved_files(&app)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pr_requires_token_clean_error() {
        let error = require_pat(None).unwrap_err();
        assert!(error.contains("No GitHub token configured"));
        assert!(error.contains("Export File"));
        assert!(require_pat(Some("   ".to_string())).is_err());
        assert_eq!(require_pat(Some(" ghp_x ".to_string())).unwrap(), "ghp_x");
    }

    #[test]
    fn repo_placeholders_and_junk_fall_back_to_the_default() {
        assert_eq!(resolve_db_repo(""), DEFAULT_DB_REPO);
        assert_eq!(
            resolve_db_repo("YOUR_GITHUB_USERNAME/dawalens-db"),
            DEFAULT_DB_REPO
        );
        assert_eq!(resolve_db_repo("not-a-repo"), DEFAULT_DB_REPO);
        assert_eq!(resolve_db_repo("../../etc"), DEFAULT_DB_REPO);
        assert_eq!(resolve_db_repo(" sidpi/dawalens-db "), "sidpi/dawalens-db");
        assert!(valid_repo("sidpi/dawalens-db"));
        assert!(!valid_repo("sidpi/dawalens-db/extra"));
    }

    #[test]
    fn export_extensions_are_explicit() {
        assert_eq!(format_extension("JSON"), Some("json"));
        assert_eq!(format_extension("txt"), Some("txt"));
        assert_eq!(format_extension("csv"), Some("csv"));
        assert_eq!(format_extension("pdf"), None);
        assert!(core_matcher::submission::SUBMISSION_DIR.starts_with("data/"));
    }
}
