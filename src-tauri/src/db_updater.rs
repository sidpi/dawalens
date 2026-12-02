//! First-launch / manual downloader for the `dawalens-db` GitHub Release.

use std::fs::{self, File};
use std::io::{self, Write};
use std::time::Duration;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{Emitter, Manager};
use tauri_plugin_store::StoreExt;

use crate::commands::DbStats;
use crate::AppState;

const STORE_PATH: &str = "settings.json";
const MANIFEST_KEY: &str = "db_manifest_url";
const PLACEHOLDER_OWNER: &str = "YOUR_GITHUB_USERNAME";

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

#[derive(Debug, Clone, Serialize)]
pub struct DownloadProgress {
    #[serde(default)]
    pub stage: String,
    pub downloaded: u64,
    pub total: u64,
    pub percent: u8,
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

struct HashingWriter<W: Write> {
    inner: W,
    hasher: Sha256,
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.hasher.update(buf);
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Download, verify, decompress, validate and hot-swap the database.
pub async fn download_and_install(
    app: &tauri::AppHandle,
    state: &AppState,
    manifest_url: &str,
) -> Result<DbUpdateInfo, String> {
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
    let total = response.content_length().unwrap_or(manifest.compressed_bytes);
    let zst_tmp = app_data.join("medicines.db.zst.tmp");
    let mut file = File::create(&zst_tmp).map_err(|error| error.to_string())?;
    let mut hasher = Sha256::new();
    let mut downloaded = 0_u64;
    let _ = app.emit(
        "db-download-progress",
        DownloadProgress {
            stage: "downloading".to_string(),
            downloaded,
            total,
            percent: 0,
        },
    );
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        file.write_all(&chunk).map_err(|error| error.to_string())?;
        hasher.update(&chunk);
        downloaded += chunk.len() as u64;
        let percent = if total == 0 {
            0
        } else {
            ((downloaded * 100) / total).min(100) as u8
        };
        let _ = app.emit(
            "db-download-progress",
            DownloadProgress {
                stage: "downloading".to_string(),
                downloaded,
                total,
                percent,
            },
        );
    }
    drop(file);
    let _ = app.emit(
        "db-download-progress",
        DownloadProgress {
            stage: "verifying".to_string(),
            downloaded,
            total,
            percent: 100,
        },
    );
    let zst_hash = hex::encode(hasher.finalize());
    if zst_hash != manifest.sha256_zst {
        let _ = fs::remove_file(&zst_tmp);
        return Err(format!(
            "zst checksum mismatch: expected {} got {}",
            manifest.sha256_zst, zst_hash
        ));
    }

    let db_tmp = app_data.join("medicines.db.tmp");
    {
        let input = File::open(&zst_tmp).map_err(|error| error.to_string())?;
        let output = File::create(&db_tmp).map_err(|error| error.to_string())?;
        let mut decoder =
            ruzstd::StreamingDecoder::new(input).map_err(|error| format!("zstd header: {error}"))?;
        let mut hashing = HashingWriter {
            inner: output,
            hasher: Sha256::new(),
        };
        io::copy(&mut decoder, &mut hashing).map_err(|error| format!("zstd stream: {error}"))?;
        hashing.flush().map_err(|error| error.to_string())?;
        let db_hash = hex::encode(hashing.hasher.finalize());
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
        return Err("downloaded database has no brands".to_string());
    }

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

    let _ = app.emit(
        "db-download-progress",
        DownloadProgress {
            stage: "installing".to_string(),
            downloaded,
            total,
            percent: 100,
        },
    );
    let conn = Connection::open(&final_path).map_err(|error| error.to_string())?;
    *state.db.lock().map_err(|error| error.to_string())? = Some(conn);
    let _ = app.emit(
        "db-download-progress",
        DownloadProgress {
            stage: "done".to_string(),
            downloaded,
            total,
            percent: 100,
        },
    );
    Ok(DbUpdateInfo {
        version: manifest.version,
        brands,
        bytes: fs::metadata(&final_path).map_err(|error| error.to_string())?.len(),
    })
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
}
