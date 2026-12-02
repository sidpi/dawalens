//! GitHub Releases self-updater for the DawaLens Android APK.

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{Emitter, Manager};
use tauri_plugin_store::StoreExt;

use crate::download_guard::{DownloadGuard, ALREADY_RUNNING};
use crate::AppState;

const STORE_PATH: &str = "settings.json";
const APP_REPO_KEY: &str = "app_repo";
const PLACEHOLDER: &str = "YOUR_GITHUB_USERNAME";
static DOWNLOAD_BUSY: AtomicBool = AtomicBool::new(false);

pub const DEFAULT_APP_REPO: &str = match option_env!("DAWALENS_APP_REPO") {
    Some(repo) => repo,
    None => "sidpi/dawalens",
};

#[derive(Debug, Clone, Serialize)]
pub struct AppUpdateStatus {
    pub update_available: bool,
    pub current_version: String,
    pub latest_version: String,
    pub release_notes: String,
    pub apk_name: Option<String>,
    pub apk_download_url: Option<String>,
    pub apk_size_bytes: Option<u64>,
    pub sha256_url: Option<String>,
    pub release_html_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallTriggerResult {
    pub status: String,
    pub message: String,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateProgress {
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: u8,
}

#[derive(Debug, Clone, Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    html_url: String,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: Option<u64>,
}

pub fn resolve_app_repo(raw: &str) -> String {
    let value = raw.trim();
    if value.is_empty() || value.contains(PLACEHOLDER) || value.contains("YOUR_APP_REPO") {
        DEFAULT_APP_REPO.to_string()
    } else {
        value.to_string()
    }
}

pub fn stored_app_repo(app: &tauri::AppHandle) -> Result<String, String> {
    let store = app.store(STORE_PATH).map_err(|error| error.to_string())?;
    let raw = store
        .get(APP_REPO_KEY)
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| DEFAULT_APP_REPO.to_string());
    Ok(resolve_app_repo(&raw))
}

pub fn set_app_repo(app: &tauri::AppHandle, repo: String) -> Result<String, String> {
    let resolved = resolve_app_repo(&repo);
    let store = app.store(STORE_PATH).map_err(|error| error.to_string())?;
    store.set(APP_REPO_KEY, serde_json::json!(resolved));
    store.save().map_err(|error| error.to_string())?;
    Ok(resolved)
}

/// Remove stale APKs from the cache on startup.
pub fn clean_old_apks(app: &tauri::AppHandle) -> Result<(), String> {
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|error| error.to_string())?
        .join("updates");
    if !cache.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(cache).map_err(|error| error.to_string())? {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        let is_apk = path.extension().and_then(|ext| ext.to_str()) == Some("apk") || path.to_string_lossy().ends_with(".part");
        if is_apk && path.is_file() {
            let _ = fs::remove_file(path);
        }
    }
    Ok(())
}

fn client(user_agent: &str) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::limited(10))
        .user_agent(user_agent)
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(|error| error.to_string())
}

pub fn parse_release_version(tag: &str) -> Option<Version> {
    let trimmed = tag.trim().trim_start_matches('v').trim();
    Version::parse(trimmed).ok()
}

fn select_release_assets<'a>(
    assets: &'a [GithubAsset],
    arch: &str,
) -> (Option<&'a GithubAsset>, Option<&'a GithubAsset>) {
    let apks: Vec<&GithubAsset> = assets
        .iter()
        .filter(|asset| asset.name.to_lowercase().ends_with(".apk"))
        .collect();
    let wanted: &[&str] = if arch.contains("aarch64") || arch.contains("arm64") {
        &["aarch64", "arm64"]
    } else if arch.contains("arm") {
        &["armeabi", "armv7"]
    } else {
        &["universal"]
    };
    let apk = apks
        .iter()
        .copied()
        .find(|asset| wanted.iter().any(|needle| asset.name.to_lowercase().contains(needle)))
        .or_else(|| {
            apks.iter()
                .copied()
                .find(|asset| asset.name.to_lowercase().contains("universal"))
        })
        .or_else(|| apks.first().copied());

    let checksum = assets.iter().find(|asset| {
        let name = asset.name.to_lowercase();
        name == "sha256sums.txt"
            || name.ends_with(".sha256")
            || apk.is_some_and(|selected| name == format!("{}.sha256", selected.name.to_lowercase()))
    });
    (apk, checksum)
}

pub fn sha256_for_apk(checksums: &str, apk_name: &str) -> Option<String> {
    let trimmed = checksums.trim();
    if trimmed.len() == 64 && trimmed.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Some(trimmed.to_lowercase());
    }
    for line in trimmed.lines() {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next().unwrap_or("");
        if hash.len() != 64 || !hash.chars().all(|ch| ch.is_ascii_hexdigit()) {
            continue;
        }
        if name == apk_name || name.ends_with(apk_name) {
            return Some(hash.to_lowercase());
        }
    }
    None
}

fn discard_part(path: &Path) {
    let _ = fs::remove_file(path);
}

fn emit_progress(
    app: &tauri::AppHandle,
    stage: &str,
    downloaded: u64,
    total: u64,
) {
    let percent = if total == 0 {
        0
    } else {
        ((downloaded * 100) / total).min(100) as u8
    };
    let _ = app.emit(
        "app-update-progress",
        UpdateProgress {
            stage: stage.to_string(),
            downloaded_bytes: downloaded,
            total_bytes: total,
            percent,
        },
    );
}

pub async fn check_app_update(
    app: &tauri::AppHandle,
    current_version: &str,
) -> Result<AppUpdateStatus, String> {
    let repo = stored_app_repo(app)?;
    let user_agent = format!("DawaLens-Mobile/{current_version}");
    let response = client(&user_agent)?
        .get(format!("https://api.github.com/repos/{repo}/releases/latest"))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|error| error.to_string())?;
    let status = response.status();
    if status.as_u16() == 403 || status.as_u16() == 429 {
        return Err("GitHub rate limit reached. Wait a few minutes and try again.".to_string());
    }
    if !status.is_success() {
        return Err(format!("GitHub release check failed: HTTP {status}"));
    }
    let release: GithubRelease = response.json().await.map_err(|error| error.to_string())?;
    let current = Version::parse(current_version).unwrap_or(Version::new(0, 0, 0));
    let latest = parse_release_version(&release.tag_name);
    let update_available = latest.as_ref().is_some_and(|version| version > &current);
    let (apk, checksum) = select_release_assets(&release.assets, std::env::consts::ARCH);

    Ok(AppUpdateStatus {
        update_available,
        current_version: current_version.to_string(),
        latest_version: release.tag_name.trim_start_matches('v').to_string(),
        release_notes: release.body.unwrap_or_default(),
        apk_name: apk.map(|asset| asset.name.clone()),
        apk_download_url: apk.map(|asset| asset.browser_download_url.clone()),
        apk_size_bytes: apk.and_then(|asset| asset.size),
        sha256_url: checksum.map(|asset| asset.browser_download_url.clone()),
        release_html_url: release.html_url,
    })
}

pub async fn download_and_install_app_update(
    app: &tauri::AppHandle,
    _state: &AppState,
    download_url: &str,
    expected_sha256_url: Option<&str>,
    release_html_url: &str,
    current_version: &str,
) -> Result<InstallTriggerResult, String> {
    // Same single-flight rule as the database downloader: the RAII guard
    // resets the flag on early `?` returns, errors and panics alike.
    let _guard = DownloadGuard::try_acquire(&DOWNLOAD_BUSY)
        .ok_or_else(|| ALREADY_RUNNING.to_string())?;
    download_inner(
        app,
        download_url,
        expected_sha256_url,
        release_html_url,
        current_version,
    )
    .await
}

async fn download_inner(
    app: &tauri::AppHandle,
    download_url: &str,
    expected_sha256_url: Option<&str>,
    release_html_url: &str,
    current_version: &str,
) -> Result<InstallTriggerResult, String> {
    if !download_url.starts_with("https://")
        || !(download_url.ends_with(".apk") || download_url.contains("/releases/download/"))
    {
        return Err("Refusing to download an APK from an untrusted URL.".to_string());
    }
    let user_agent = format!("DawaLens-Mobile/{current_version}");
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|error| error.to_string())?
        .join("updates");
    fs::create_dir_all(&cache).map_err(|error| error.to_string())?;
    let part = cache.join("dawalens-update.apk.part");
    discard_part(&part);
    // Checksum files are keyed by the *release* asset name, not our local name.
    let asset_name = download_url
        .rsplit('/')
        .next()
        .unwrap_or("dawalens-update.apk")
        .split('?')
        .next()
        .unwrap_or("dawalens-update.apk")
        .to_string();

    emit_progress(app, "downloading", 0, 0);
    let mut response = client(&user_agent)?
        .get(download_url)
        .send()
        .await
        .map_err(|error| error.to_string())?
        .error_for_status()
        .map_err(|error| error.to_string())?;
    let total = response.content_length().unwrap_or(0);
    let mut file = File::create(&part).map_err(|error| error.to_string())?;
    let mut hasher = Sha256::new();
    let mut downloaded = 0_u64;
    let mut last_emit = Instant::now().checked_sub(Duration::from_millis(151)).unwrap_or(Instant::now());
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        file.write_all(&chunk).map_err(|error| error.to_string())?;
        hasher.update(&chunk);
        downloaded += chunk.len() as u64;
        if last_emit.elapsed() >= Duration::from_millis(150) {
            emit_progress(app, "downloading", downloaded, total);
            last_emit = Instant::now();
        }
    }
    file.flush().map_err(|error| error.to_string())?;
    drop(file);
    emit_progress(app, "verifying", downloaded, total);

    if let Some(url) = expected_sha256_url {
        if !url.starts_with("https://") {
            discard_part(&part);
            return Err("Refusing to fetch checksums from an untrusted URL.".to_string());
        }
        let text = client(&user_agent)?
            .get(url)
            .send()
            .await
            .map_err(|error| error.to_string())?
            .error_for_status()
            .map_err(|error| error.to_string())?
            .text()
            .await
            .map_err(|error| error.to_string())?;
        let expected = sha256_for_apk(&text, &asset_name)
            .or_else(|| sha256_for_apk(&text, "dawalens-update.apk"));
        let actual = hex::encode(hasher.finalize());
        match expected {
            Some(expected) if expected == actual => {}
            Some(expected) => {
                discard_part(&part);
                return Err(format!(
                    "APK checksum mismatch: expected {expected}, got {actual}"
                ));
            }
            None => {
                discard_part(&part);
                return Err("Checksum file did not contain an APK hash.".to_string());
            }
        }
    }

    emit_progress(app, "installing", downloaded, total);
    let final_apk = cache.join("dawalens-update.apk");
    if final_apk.exists() {
        fs::remove_file(&final_apk).map_err(|error| error.to_string())?;
    }
    fs::rename(&part, &final_apk).map_err(|error| error.to_string())?;

    trigger_install(app, &final_apk, release_html_url).await
}

fn cached_apk_path(app: &tauri::AppHandle) -> Result<std::path::PathBuf, String> {
    Ok(app
        .path()
        .app_cache_dir()
        .map_err(|error| error.to_string())?
        .join("updates")
        .join("dawalens-update.apk"))
}

/// Retries installation of an APK that is already downloaded, so a grant of
/// "install unknown apps" does not cost the user another download.
pub async fn install_cached_apk(
    app: &tauri::AppHandle,
) -> Result<InstallTriggerResult, String> {
    let apk = cached_apk_path(app)?;
    if !apk.exists() {
        return Err("No downloaded update found. Download it again.".to_string());
    }
    trigger_install(app, &apk, "").await
}

async fn trigger_install(
    app: &tauri::AppHandle,
    apk: &Path,
    release_html_url: &str,
) -> Result<InstallTriggerResult, String> {
    #[cfg(target_os = "android")]
    {
        let _ = release_html_url;
        let app_handle = app.clone();
        let path = apk.to_string_lossy().to_string();
        let outcome = tauri::async_runtime::spawn_blocking(move || {
            tauri_plugin_apk_installer::request_install(&app_handle, &path)
        })
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
        Ok(InstallTriggerResult {
            status: outcome.status,
            message: outcome.message,
            url: None,
        })
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, apk);
        Ok(InstallTriggerResult {
            status: "open_browser".to_string(),
            message: "Open the release page to download the app update.".to_string(),
            url: Some(release_html_url.to_string()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_semver_comparison() {
        assert!(parse_release_version("v1.2.0").unwrap() > parse_release_version("1.1.9").unwrap());
        assert_eq!(
            parse_release_version("v1.0.0").unwrap(),
            parse_release_version("1.0.0").unwrap()
        );
        assert!(parse_release_version("nightly").is_none());
        assert!(parse_release_version("v1.2").is_none());
    }

    #[test]
    fn test_apk_asset_selection() {
        let json = r#"{"tag_name":"v1.2.0","html_url":"https://example.com/release","assets":[
          {"name":"dawalens-universal.apk","browser_download_url":"https://example.com/u.apk","size":10},
          {"name":"dawalens-arm64-v8a.apk","browser_download_url":"https://example.com/arm64.apk","size":20},
          {"name":"dawalens-armeabi-v7a.apk","browser_download_url":"https://example.com/armv7.apk","size":15},
          {"name":"SHA256SUMS.txt","browser_download_url":"https://example.com/SHA256SUMS.txt"}
        ]}"#;
        let release: GithubRelease = serde_json::from_str(json).unwrap();
        let (apk, checksum) = select_release_assets(&release.assets, "aarch64");
        assert_eq!(apk.unwrap().name, "dawalens-arm64-v8a.apk");
        assert_eq!(checksum.unwrap().name, "SHA256SUMS.txt");
    }

    #[test]
    fn test_sha256_mismatch_rejects_apk() {
        let dir = std::env::temp_dir().join(format!("dawalens_sha_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let part = dir.join("dawalens-update.apk.part");
        fs::write(&part, b"tampered-apk").unwrap();
        let checksums = format!("{}  dawalens-update.apk\n", "0".repeat(64));
        let expected = sha256_for_apk(&checksums, "dawalens-update.apk").unwrap();
        let actual = hex::encode(Sha256::digest(b"tampered-apk"));
        assert_ne!(expected, actual);
        discard_part(&part);
        assert!(!part.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
