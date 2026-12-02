//! First-launch / manual downloader for the `dawalens-db` GitHub Release.
//!
//! Only one download may run at a time (`DownloadGuard`), it writes to a
//! temp file unique to its session, and it publishes one throttled, monotonic
//! 0–100 % progress series so the phone never shows three climbing numbers.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{Emitter, Manager};
use tauri_plugin_store::StoreExt;

use crate::commands::DbStats;
use crate::download_guard::{DownloadGuard, ALREADY_RUNNING};
use crate::AppState;

const STORE_PATH: &str = "settings.json";
const MANIFEST_KEY: &str = "db_manifest_url";
const PLACEHOLDER_OWNER: &str = "YOUR_GITHUB_USERNAME";
/// Progress is emitted at most this often; stage changes always emit.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(180);

pub const DEFAULT_DB_MANIFEST_URL: &str = match option_env!("DAWALENS_DB_MANIFEST_URL") {
    Some(url) => url,
    None => "https://github.com/sidpi/dawalens-db/releases/download/db-latest/manifest.json",
};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DbManifest {
    pub schema_version: u32,
    pub version: String,
    pub download_url: String,
    pub sha256_zst: String,
    pub sha256_db: String,
    #[serde(default)]
    pub compressed_bytes: u64,
    #[serde(default)]
    pub uncompressed_bytes: u64,
    #[serde(default)]
    pub brand_count: u64,
    #[serde(default)]
    pub alias_count: u64,
    #[serde(default)]
    pub generic_count: u64,
    #[serde(default)]
    pub built_at: String,
}

/// One snapshot of the single running download. `seq` is strictly increasing
/// per `download_id`; `percent` never goes down.
#[derive(Debug, Clone, Serialize)]
pub struct DownloadProgress {
    #[serde(default)]
    pub stage: String,
    pub downloaded: u64,
    pub total: u64,
    pub percent: u8,
    pub download_id: u64,
    pub seq: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DbDownloadState {
    pub in_progress: bool,
    pub download_id: u64,
    pub progress: Option<DownloadProgress>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DbUpdateStatus {
    pub update_available: bool,
    pub current_version: String,
    pub latest_version: String,
    pub brand_count: u64,
    pub compressed_bytes: u64,
    pub is_seed_only: bool,
    pub built_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DbUpdateInfo {
    pub version: String,
    pub brands: i64,
    pub bytes: u64,
}

/// The five phases of one install, mapped onto a single 0–100 % scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadStage {
    Downloading,
    Verifying,
    Extracting,
    Swapping,
    Ready,
}

impl DownloadStage {
    pub fn as_str(self) -> &'static str {
        match self {
            DownloadStage::Downloading => "downloading",
            DownloadStage::Verifying => "verifying",
            DownloadStage::Extracting => "extracting",
            DownloadStage::Swapping => "swapping",
            DownloadStage::Ready => "ready",
        }
    }

    /// `downloaded/total` is the ratio inside the stage's own sub-band.
    fn percent(self, downloaded: u64, total: u64) -> u8 {
        let ratio = |span: u32| -> u32 {
            if total == 0 {
                0
            } else {
                ((downloaded.min(total) as u128 * span as u128) / total as u128) as u32
            }
        };
        match self {
            DownloadStage::Downloading => ratio(75) as u8,                    // 0–75
            DownloadStage::Verifying => 78,                                    // fixed
            DownloadStage::Extracting => (80 + ratio(16)) as u8,               // 80–96
            DownloadStage::Swapping => 98,                                     // fixed
            DownloadStage::Ready => 100,
        }
    }
}

/// Turns stage updates into throttled, monotonically increasing events.
pub struct ProgressTracker {
    download_id: u64,
    seq: u64,
    percent: u8,
    stage: Option<DownloadStage>,
    last_emit: Instant,
    throttle: Duration,
}

impl ProgressTracker {
    pub fn new(download_id: u64, throttle: Duration) -> Self {
        Self {
            download_id,
            seq: 0,
            percent: 0,
            stage: None,
            last_emit: Instant::now(),
            throttle,
        }
    }

    /// `None` means "too soon, skip this tick". A stage change or `force`
    /// always produces an event, and the percent never decreases.
    pub fn next(
        &mut self,
        stage: DownloadStage,
        downloaded: u64,
        total: u64,
        force: bool,
    ) -> Option<DownloadProgress> {
        let stage_changed = self.stage != Some(stage);
        if !force && !stage_changed && self.last_emit.elapsed() < self.throttle {
            return None;
        }
        let percent = stage.percent(downloaded, total).max(self.percent);
        self.percent = percent;
        self.stage = Some(stage);
        self.seq += 1;
        self.last_emit = Instant::now();
        Some(DownloadProgress {
            stage: stage.as_str().to_string(),
            downloaded,
            total,
            percent,
            download_id: self.download_id,
            seq: self.seq,
        })
    }
}

fn publish(
    app: &tauri::AppHandle,
    state: &AppState,
    tracker: &mut ProgressTracker,
    stage: DownloadStage,
    downloaded: u64,
    total: u64,
    force: bool,
) {
    if let Some(progress) = tracker.next(stage, downloaded, total, force) {
        if let Ok(mut slot) = state.db_download_progress.lock() {
            *slot = Some(progress.clone());
        }
        let _ = app.emit("db-download-progress", progress);
    }
}

/// Old builds shipped an `OWNER/REPO` placeholder in the store; migrate it.
pub fn resolve_manifest_url(raw: &str) -> String {
    let value = raw.trim();
    if value.is_empty() || value.contains(PLACEHOLDER_OWNER) {
        DEFAULT_DB_MANIFEST_URL.to_string()
    } else {
        value.to_string()
    }
}

pub fn stored_manifest_url(app: &tauri::AppHandle) -> Result<String, String> {
    let store = app.store(STORE_PATH).map_err(|error| error.to_string())?;
    let raw = store
        .get(MANIFEST_KEY)
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| DEFAULT_DB_MANIFEST_URL.to_string());
    Ok(resolve_manifest_url(&raw))
}

pub fn set_manifest_url(app: &tauri::AppHandle, url: String) -> Result<String, String> {
    let resolved = resolve_manifest_url(&url);
    let store = app.store(STORE_PATH).map_err(|error| error.to_string())?;
    store.set(MANIFEST_KEY, serde_json::json!(resolved));
    store.save().map_err(|error| error.to_string())?;
    Ok(resolved)
}

pub fn current_version(state: &AppState) -> String {
    state
        .db_path
        .parent()
        .and_then(|parent| fs::read_to_string(parent.join("db_version.txt")).ok())
        .unwrap_or_else(|| "none".to_string())
        .trim()
        .to_string()
}

fn is_seed_only(state: &AppState) -> bool {
    let Ok(guard) = state.db.lock() else {
        return true;
    };
    let Some(conn) = guard.as_ref() else {
        return true;
    };
    let brands: i64 = conn
        .query_row("SELECT COUNT(*) FROM brands", [], |row| row.get(0))
        .unwrap_or(0);
    brands < 1000
}

/// Removes half-written temp files left by a killed download. Called on
/// startup, before any new download can pick a session id.
pub fn clean_stale_parts(app: &tauri::AppHandle) -> Result<(), String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    if !dir.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(&dir).map_err(|error| error.to_string())? {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let is_part = name.starts_with("medicines-") && name.ends_with(".part");
        let is_legacy = name == "medicines.db.zst.tmp" || name == "medicines.db.tmp";
        if is_part || is_legacy {
            let _ = fs::remove_file(path);
        }
    }
    Ok(())
}

pub async fn check_db_update(
    app: &tauri::AppHandle,
    state: &AppState,
) -> Result<DbUpdateStatus, String> {
    let url = stored_manifest_url(app)?;
    let manifest = fetch_manifest(&url).await?;
    let current = current_version(state);
    Ok(DbUpdateStatus {
        update_available: current != manifest.version.trim() || is_seed_only(state),
        current_version: current,
        latest_version: manifest.version,
        brand_count: manifest.brand_count,
        compressed_bytes: manifest.compressed_bytes,
        is_seed_only: is_seed_only(state),
        built_at: manifest.built_at,
    })
}

/// The snapshot the Settings sheet resumes from after a remount.
#[tauri::command]
pub fn get_db_download_state(
    state: tauri::State<'_, AppState>,
) -> Result<DbDownloadState, String> {
    let progress = state
        .db_download_progress
        .lock()
        .map_err(|error| error.to_string())?
        .clone();
    Ok(DbDownloadState {
        in_progress: state.db_download_in_progress.load(Ordering::SeqCst),
        download_id: state.active_download_id.load(Ordering::SeqCst),
        progress,
    })
}

pub async fn download_full_database(
    app: &tauri::AppHandle,
    state: &AppState,
) -> Result<DbStats, String> {
    let url = stored_manifest_url(app)?;
    let info = download_and_install(app, state, &url).await?;
    let guard = state.db.lock().map_err(|error| error.to_string())?;
    let conn = guard.as_ref().ok_or_else(|| "database not ready".to_string())?;
    let aliases = conn
        .query_row("SELECT COUNT(*) FROM brand_aliases", [], |row| row.get(0))
        .unwrap_or(0);
    let generics = conn
        .query_row("SELECT COUNT(*) FROM janaushadhi_generics", [], |row| row.get(0))
        .unwrap_or(0);
    Ok(DbStats {
        brands: info.brands,
        aliases,
        generics,
        version: info.version,
    })
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::limited(10))
        .user_agent(concat!("DawaLens-Mobile/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(|error| error.to_string())
}

pub async fn fetch_manifest(url: &str) -> Result<DbManifest, String> {
    let response = client()?
        .get(resolve_manifest_url(url))
        .send()
        .await
        .map_err(|error| error.to_string())?
        .error_for_status()
        .map_err(|error| error.to_string())?;
    response.json::<DbManifest>().await.map_err(|error| error.to_string())
}

/// Download, verify, decompress, validate and hot-swap the database.
///
/// Also the first-launch path (`ensure_db_installed`), so the single-flight
/// guard here is what stops StrictMode's double mount from downloading twice.
pub async fn download_and_install(
    app: &tauri::AppHandle,
    state: &AppState,
    manifest_url: &str,
) -> Result<DbUpdateInfo, String> {
    // Acquire before any network call; the guard releases on every exit path.
    let _guard = DownloadGuard::try_acquire(&state.db_download_in_progress)
        .ok_or_else(|| ALREADY_RUNNING.to_string())?;
    let download_id = state.active_download_id.fetch_add(1, Ordering::SeqCst) + 1;
    let mut tracker = ProgressTracker::new(download_id, PROGRESS_INTERVAL);

    let manifest = fetch_manifest(manifest_url).await?;
    let app_data = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    fs::create_dir_all(&app_data).map_err(|error| error.to_string())?;

    let mut response = client()?
        .get(&manifest.download_url)
        .send()
        .await
        .map_err(|error| error.to_string())?
        .error_for_status()
        .map_err(|error| error.to_string())?;
    // Locked once: a chunked response would otherwise report a moving total.
    let total = response.content_length().unwrap_or(manifest.compressed_bytes);
    let zst_tmp = app_data.join(format!("medicines-{download_id}.db.zst.part"));
    let mut file = File::create(&zst_tmp).map_err(|error| error.to_string())?;
    let mut hasher = Sha256::new();
    let mut downloaded = 0_u64;
    publish(app, state, &mut tracker, DownloadStage::Downloading, 0, total, true);
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        file.write_all(&chunk).map_err(|error| error.to_string())?;
        hasher.update(&chunk);
        downloaded += chunk.len() as u64;
        publish(
            app,
            state,
            &mut tracker,
            DownloadStage::Downloading,
            downloaded,
            total,
            false,
        );
    }
    file.flush().map_err(|error| error.to_string())?;
    drop(file);
    publish(app, state, &mut tracker, DownloadStage::Verifying, downloaded, total, true);

    let zst_hash = hex::encode(hasher.finalize());
    if zst_hash != manifest.sha256_zst {
        let _ = fs::remove_file(&zst_tmp);
        return Err(format!(
            "zst checksum mismatch: expected {} got {}",
            manifest.sha256_zst, zst_hash
        ));
    }

    let db_tmp = app_data.join(format!("medicines-{download_id}.db.part"));
    let uncompressed_total = manifest.uncompressed_bytes.max(1);
    publish(app, state, &mut tracker, DownloadStage::Extracting, 0, uncompressed_total, true);
    {
        let input = File::open(&zst_tmp).map_err(|error| error.to_string())?;
        let mut output = File::create(&db_tmp).map_err(|error| error.to_string())?;
        let mut decoder =
            ruzstd::StreamingDecoder::new(input).map_err(|error| format!("zstd header: {error}"))?;
        let mut hasher = Sha256::new();
        let mut written = 0_u64;
        let mut buffer = vec![0_u8; 64 * 1024];
        loop {
            let read = decoder
                .read(&mut buffer)
                .map_err(|error| format!("zstd stream: {error}"))?;
            if read == 0 {
                break;
            }
            output
                .write_all(&buffer[..read])
                .map_err(|error| error.to_string())?;
            hasher.update(&buffer[..read]);
            written += read as u64;
            publish(
                app,
                state,
                &mut tracker,
                DownloadStage::Extracting,
                written,
                uncompressed_total,
                false,
            );
        }
        output.flush().map_err(|error| error.to_string())?;
        drop(output);
        let db_hash = hex::encode(hasher.finalize());
        if db_hash != manifest.sha256_db {
            let _ = fs::remove_file(&db_tmp);
            return Err(format!(
                "db checksum mismatch: expected {} got {}",
                manifest.sha256_db, db_hash
            ));
        }
    }

    let brands: i64 = {
        let conn = Connection::open(&db_tmp).map_err(|error| error.to_string())?;
        conn.query_row("SELECT COUNT(*) FROM brands", [], |row| row.get(0))
            .map_err(|error| error.to_string())?
    };
    if brands <= 0 {
        let _ = fs::remove_file(&db_tmp);
        return Err("downloaded database has no brands".to_string());
    }

    publish(app, state, &mut tracker, DownloadStage::Swapping, downloaded, total, true);
    let final_path = app_data.join("medicines.db");
    if final_path.exists() {
        fs::remove_file(&final_path).map_err(|error| error.to_string())?;
    }
    fs::rename(&db_tmp, &final_path).map_err(|error| error.to_string())?;
    fs::write(
        app_data.join("db_version.txt"),
        manifest.version.as_bytes(),
    )
    .map_err(|error| error.to_string())?;
    let _ = fs::remove_file(&zst_tmp);

    let conn = Connection::open(&final_path).map_err(|error| error.to_string())?;
    *state.db.lock().map_err(|error| error.to_string())? = Some(conn);
    publish(app, state, &mut tracker, DownloadStage::Ready, downloaded, total, true);

    Ok(DbUpdateInfo {
        version: manifest.version,
        brands,
        bytes: file_size(&final_path).map_err(|error| error.to_string())?,
    })
}

fn file_size(path: &Path) -> std::io::Result<u64> {
    fs::metadata(path).map(|metadata| metadata.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_placeholder_manifest_url_migrates() {
        assert_eq!(
            resolve_manifest_url("https://github.com/YOUR_GITHUB_USERNAME/dawalens-db/releases/download/db-latest/manifest.json"),
            DEFAULT_DB_MANIFEST_URL
        );
        assert_eq!(resolve_manifest_url("   "), DEFAULT_DB_MANIFEST_URL);
        let custom = "https://example.com/manifest.json";
        assert_eq!(resolve_manifest_url(custom), custom);
    }

    #[test]
    fn manifest_url_default_is_github_release() {
        assert!(DEFAULT_DB_MANIFEST_URL.contains("dawalens-db"));
        assert!(DEFAULT_DB_MANIFEST_URL.ends_with("manifest.json"));
    }

    #[test]
    fn progress_seq_increases_and_percent_never_drops() {
        let mut tracker = ProgressTracker::new(7, Duration::from_millis(0));
        let mut last_seq = 0;
        let mut last_percent = 0;
        let steps = [
            (DownloadStage::Downloading, 0_u64, 40_600_000_u64),
            (DownloadStage::Downloading, 10_000_000, 40_600_000),
            (DownloadStage::Downloading, 20_300_000, 40_600_000),
            (DownloadStage::Downloading, 40_600_000, 40_600_000),
            (DownloadStage::Verifying, 40_600_000, 40_600_000),
            (DownloadStage::Extracting, 0, 96_000_000),
            (DownloadStage::Extracting, 48_000_000, 96_000_000),
            (DownloadStage::Extracting, 96_000_000, 96_000_000),
            (DownloadStage::Swapping, 40_600_000, 40_600_000),
            (DownloadStage::Ready, 40_600_000, 40_600_000),
        ];
        for (stage, downloaded, total) in steps {
            let progress = tracker
                .next(stage, downloaded, total, false)
                .expect("throttle is zero, every tick emits");
            assert_eq!(progress.download_id, 7);
            assert!(progress.seq > last_seq, "seq must strictly increase");
            assert!(
                progress.percent >= last_percent,
                "percent went backwards: {} -> {} at {}",
                last_percent,
                progress.percent,
                progress.stage
            );
            assert!(progress.percent <= 100);
            last_seq = progress.seq;
            last_percent = progress.percent;
        }
        assert_eq!(last_percent, 100);
        assert_eq!(last_seq, 10);
    }

    #[test]
    fn stage_transitions_emit_even_within_the_throttle_window() {
        let mut tracker = ProgressTracker::new(3, Duration::from_secs(10));
        let first = tracker
            .next(DownloadStage::Downloading, 0, 100, false)
            .expect("first stage always emits");
        assert_eq!(first.percent, 0);
        assert!(
            tracker
                .next(DownloadStage::Downloading, 50, 100, false)
                .is_none(),
            "same stage inside 10 s must be throttled"
        );
        let verifying = tracker
            .next(DownloadStage::Verifying, 100, 100, false)
            .expect("stage change must emit");
        assert_eq!(verifying.seq, first.seq + 1);
        assert_eq!(verifying.percent, 78);
        let ready = tracker
            .next(DownloadStage::Ready, 100, 100, true)
            .expect("force always emits");
        assert_eq!(ready.percent, 100);
    }

    #[test]
    fn downloading_cannot_reach_the_verifying_band() {
        let mut tracker = ProgressTracker::new(1, Duration::from_millis(0));
        let start = tracker.next(DownloadStage::Downloading, 0, 100, true).unwrap();
        let mid = tracker.next(DownloadStage::Downloading, 50, 100, false).unwrap();
        assert_eq!(start.percent, 0);
        assert_eq!(mid.percent, 37);
        let done = tracker.next(DownloadStage::Downloading, 100, 100, false).unwrap();
        assert_eq!(done.percent, 75);
    }

    #[test]
    fn stale_part_files_are_recognisable() {
        let is_part = |name: &str| name.starts_with("medicines-") && name.ends_with(".part");
        assert!(is_part("medicines-3.db.zst.part"));
        assert!(is_part("medicines-12.db.part"));
        assert!(!is_part("medicines.db"));
        assert!(!is_part("db_version.txt"));
    }
}
