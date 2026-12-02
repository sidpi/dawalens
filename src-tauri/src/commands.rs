//! Tauri IPC commands. Heavy work runs off the UI thread.

use base64::Engine;
use core_matcher::{
    ModelTarget, ProviderKind, ProviderRouter, RouterConfig, ScanResult,
};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, State};
use tauri_plugin_store::StoreExt;

use crate::app_updater::{self, AppUpdateStatus, InstallTriggerResult};
use crate::db_updater::{self, DbManifest, DbUpdateInfo, DbUpdateStatus};
use crate::AppState;

const STORE_PATH: &str = "settings.json";

#[derive(Debug, Serialize)]
pub struct MedicineSummary {
    pub brand_name: String,
    pub manufacturer: String,
    pub price_inr: f64,
    pub pack_size: String,
    pub plain_category: String,
    pub common_use_en: String,
}

#[derive(Debug, Serialize)]
pub struct DbStats {
    pub brands: i64,
    pub aliases: i64,
    pub generics: i64,
    pub version: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct UserSettings {
    pub gemini_api_key: Option<String>,
    pub opencode_api_key: Option<String>,
    pub opencode_base_url: Option<String>,
    pub gemini_model: Option<String>,
    pub opencode_model: Option<String>,
    /// "gemini" or "opencode_zen"; controls which provider is tried first.
    pub active_provider: String,
    pub app_repo: String,
    /// `owner/repo` that receives medicine submissions (dawalens-db).
    pub db_repo: String,
    /// Optional fine-grained GitHub PAT; never compiled in, store-only.
    pub github_pat: Option<String>,
    pub target_lang: String,
    pub font_scale: f64,
}

fn setting_string(store: &tauri_plugin_store::Store<tauri::Wry>, key: &str) -> Option<String> {
    store
        .get(key)
        .and_then(|value| value.as_str().map(str::to_string))
        .filter(|value| !value.is_empty())
}

/// Stored settings override the environment; the active provider decides which
/// models are tried first. Matching logic itself is untouched.
pub(crate) fn router_config(store: &tauri_plugin_store::Store<tauri::Wry>) -> RouterConfig {
    let env_key = |name: &str| {
        std::env::var(name)
            .ok()
            .filter(|value| !value.trim().is_empty())
    };
    let gemini_key = setting_string(store, "gemini_api_key").or_else(|| env_key("GEMINI_API_KEY"));
    let opencode_key =
        setting_string(store, "opencode_api_key").or_else(|| env_key("OPENCODE_API_KEY"));

    let active = setting_string(store, "active_provider").unwrap_or_else(|| "gemini".to_string());
    let mut config = if active == "opencode_zen" {
        RouterConfig::opencode_first(opencode_key, gemini_key)
    } else {
        RouterConfig::gemini_first(gemini_key, opencode_key)
    };

    if let Some(url) = setting_string(store, "opencode_base_url") {
        config.opencode_base_url = url;
    }

    let (provider, model_key) = if active == "opencode_zen" {
        (ProviderKind::OpenCodeZen, "opencode_model")
    } else {
        (ProviderKind::Gemini, "gemini_model")
    };
    if let Some(model) = setting_string(store, model_key) {
        config.route_order.retain(|target| target.provider != provider);
        config
            .route_order
            .insert(0, ModelTarget::new(provider, model));
    }

    config
}

#[tauri::command]
pub async fn analyze_strip(
    app: AppHandle,
    state: State<'_, AppState>,
    images_base64: Vec<String>,
    target_lang: String,
) -> Result<ScanResult, String> {
    let store = app.store(STORE_PATH).map_err(|error| error.to_string())?;
    let router = ProviderRouter::new(router_config(&store));

    let decoded = tauri::async_runtime::spawn_blocking(move || {
        images_base64
            .iter()
            .map(|value| base64::engine::general_purpose::STANDARD.decode(value))
            .collect::<Result<Vec<_>, _>>()
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())?;

    // Open the bootstrapped DB off-thread; the Mutex is not held across await.
    let db_path = state.db_path.clone();
    let conn = tauri::async_runtime::spawn_blocking(move || rusqlite::Connection::open(db_path))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;

    // The pipeline's `&Connection` is not Send, so run it to completion on a
    // blocking thread with the async runtime handle (no UI-thread stall).
    let handle = tauri::async_runtime::handle().clone();
    tauri::async_runtime::spawn_blocking(move || {
        handle.block_on(core_matcher::pipeline::analyze_strip_photos(
            &conn,
            &router,
            decoded,
            &target_lang,
        ))
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn search_medicine_manual(
    state: State<'_, AppState>,
    query: String,
) -> Result<Vec<MedicineSummary>, String> {
    let guard = state.db.lock().map_err(|error| error.to_string())?;
    let conn = guard.as_ref().ok_or_else(|| "database is not ready".to_string())?;
    let fragment = query.trim().replace('"', "\"\"");
    let columns = "brand_name, manufacturer, price_inr, pack_size, plain_category, common_use_en";

    let mut results = Vec::new();
    // One phrase per token: a single quoted phrase would demand the whole query
    // as contiguous text, which misses "Pan D" style spacing in the database.
    let phrases: Vec<String> = fragment
        .split_whitespace()
        .filter(|token| token.chars().count() >= 3)
        .map(|token| format!("\"{}\"", token))
        .collect();
    if !phrases.is_empty() {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT b.{columns} FROM brands_fts f JOIN brands b ON b.id = f.rowid
                 WHERE brands_fts MATCH ?1 ORDER BY bm25(brands_fts) LIMIT 20"
            ))
            .map_err(|error| error.to_string())?;
        let rows = stmt
            .query_map(params![phrases.join(" OR ")], |row| {
                Ok(MedicineSummary {
                    brand_name: row.get(0)?,
                    manufacturer: row.get(1)?,
                    price_inr: row.get(2)?,
                    pack_size: row.get(3)?,
                    plain_category: row.get(4)?,
                    common_use_en: row.get(5)?,
                })
            })
            .map_err(|error| error.to_string())?;
        for row in rows {
            results.push(row.map_err(|error| error.to_string())?);
        }
    } else if !fragment.is_empty() {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {columns} FROM brands WHERE brand_name_norm LIKE ?1 LIMIT 20"
            ))
            .map_err(|error| error.to_string())?;
        let rows = stmt
            .query_map(params![format!("%{}%", fragment)], |row| {
                Ok(MedicineSummary {
                    brand_name: row.get(0)?,
                    manufacturer: row.get(1)?,
                    price_inr: row.get(2)?,
                    pack_size: row.get(3)?,
                    plain_category: row.get(4)?,
                    common_use_en: row.get(5)?,
                })
            })
            .map_err(|error| error.to_string())?;
        for row in rows {
            results.push(row.map_err(|error| error.to_string())?);
        }
    }
    Ok(results)
}

#[tauri::command]
pub fn get_db_stats(state: State<'_, AppState>) -> Result<DbStats, String> {
    let guard = state.db.lock().map_err(|error| error.to_string())?;
    let conn = guard.as_ref().ok_or_else(|| "database is not ready".to_string())?;
    let brands = conn
        .query_row("SELECT COUNT(*) FROM brands", [], |row| row.get(0))
        .map_err(|error| error.to_string())?;
    let aliases = conn
        .query_row("SELECT COUNT(*) FROM brand_aliases", [], |row| row.get(0))
        .unwrap_or(0);
    let generics = conn
        .query_row("SELECT COUNT(*) FROM janaushadhi_generics", [], |row| row.get(0))
        .map_err(|error| error.to_string())?;
    let version = state
        .db_path
        .parent()
        .and_then(|parent| std::fs::read_to_string(parent.join("db_version.txt")).ok())
        .unwrap_or_else(|| "seed".to_string());
    Ok(DbStats {
        brands,
        aliases,
        generics,
        version: version.trim().to_string(),
    })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn save_settings(
    app: AppHandle,
    api_key: Option<String>,
    opencode_api_key: Option<String>,
    opencode_base_url: Option<String>,
    gemini_model: Option<String>,
    opencode_model: Option<String>,
    active_provider: Option<String>,
    app_repo: Option<String>,
    target_lang: String,
) -> Result<(), String> {
    let store = app.store(STORE_PATH).map_err(|error| error.to_string())?;
    let optional = |key: &str, value: Option<String>| {
        store.set(
            key,
            match value.map(|text| text.trim().to_string()) {
                Some(text) if !text.is_empty() => json!(text),
                _ => serde_json::Value::Null,
            },
        );
    };
    optional("gemini_api_key", api_key);
    optional("opencode_api_key", opencode_api_key);
    optional("opencode_base_url", opencode_base_url);
    optional("gemini_model", gemini_model);
    optional("opencode_model", opencode_model);
    optional("app_repo", app_repo);
    store.set(
        "active_provider",
        json!(active_provider.unwrap_or_else(|| "gemini".to_string())),
    );
    store.set("target_lang", json!(target_lang));
    if store.get("font_scale").is_none() {
        store.set("font_scale", json!(1.0_f64));
    }
    store.save().map_err(|error| error.to_string())
}

#[tauri::command]
pub fn load_settings(app: AppHandle) -> Result<UserSettings, String> {
    let store = app.store(STORE_PATH).map_err(|error| error.to_string())?;
    let target_lang = setting_string(&store, "target_lang").unwrap_or_else(|| "hi".to_string());
    let font_scale = store
        .get("font_scale")
        .and_then(|value| value.as_f64())
        .unwrap_or(1.0);
    Ok(UserSettings {
        gemini_api_key: setting_string(&store, "gemini_api_key").or_else(|| {
            std::env::var("GEMINI_API_KEY")
                .ok()
                .filter(|value| !value.trim().is_empty())
        }),
        opencode_api_key: setting_string(&store, "opencode_api_key"),
        opencode_base_url: setting_string(&store, "opencode_base_url"),
        gemini_model: setting_string(&store, "gemini_model"),
        opencode_model: setting_string(&store, "opencode_model"),
        active_provider: setting_string(&store, "active_provider")
            .unwrap_or_else(|| "gemini".to_string()),
        app_repo: app_updater::resolve_app_repo(
            &setting_string(&store, "app_repo").unwrap_or_default(),
        ),
        db_repo: crate::submissions::resolve_db_repo(
            &setting_string(&store, "db_repo").unwrap_or_default(),
        ),
        github_pat: setting_string(&store, "github_pat"),
        target_lang,
        font_scale,
    })
}

#[tauri::command]
pub fn get_db_manifest_url(app: AppHandle) -> Result<String, String> {
    db_updater::stored_manifest_url(&app)
}

#[tauri::command]
pub fn set_db_manifest_url(app: AppHandle, url: String) -> Result<String, String> {
    db_updater::set_manifest_url(&app, url)
}

#[tauri::command]
pub async fn check_db_updates(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<DbManifest>, String> {
    let url = db_updater::stored_manifest_url(&app)?;
    let manifest = db_updater::fetch_manifest(&url).await?;
    let local = state
        .db_path
        .parent()
        .and_then(|parent| std::fs::read_to_string(parent.join("db_version.txt")).ok())
        .unwrap_or_default();
    if local.trim() == manifest.version.trim() {
        Ok(None)
    } else {
        Ok(Some(manifest))
    }
}

#[tauri::command]
pub async fn download_full_db(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DbUpdateInfo, String> {
    let url = db_updater::stored_manifest_url(&app)?;
    db_updater::download_and_install(&app, &state, &url).await
}

/// Called on app start: downloads the release DB when no local copy exists.
#[tauri::command]
pub async fn ensure_db_installed(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<DbUpdateInfo>, String> {
    let ready = state.db.lock().map_err(|error| error.to_string())?.is_some();
    if ready {
        return Ok(None);
    }
    let url = db_updater::stored_manifest_url(&app)?;
    Ok(Some(
        db_updater::download_and_install(&app, &state, &url).await?,
    ))
}

#[tauri::command]
pub async fn check_db_update(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DbUpdateStatus, String> {
    db_updater::check_db_update(&app, &state).await
}

#[tauri::command]
pub async fn download_full_database(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DbStats, String> {
    db_updater::download_full_database(&app, &state).await
}

#[tauri::command]
pub async fn check_app_update(app: AppHandle) -> Result<AppUpdateStatus, String> {
    let version = app.package_info().version.to_string();
    app_updater::check_app_update(&app, &version).await
}

#[tauri::command]
pub async fn download_and_install_app_update(
    app: AppHandle,
    state: State<'_, AppState>,
    download_url: String,
    expected_sha256_url: Option<String>,
    release_html_url: String,
) -> Result<InstallTriggerResult, String> {
    let version = app.package_info().version.to_string();
    app_updater::download_and_install_app_update(
        &app,
        &state,
        &download_url,
        expected_sha256_url.as_deref(),
        &release_html_url,
        &version,
    )
    .await
}

#[tauri::command]
pub async fn install_downloaded_update(app: AppHandle) -> Result<InstallTriggerResult, String> {
    app_updater::install_cached_apk(&app).await
}

#[tauri::command]
pub fn get_app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

#[tauri::command]
pub fn get_app_repo(app: AppHandle) -> Result<String, String> {
    app_updater::stored_app_repo(&app)
}

#[tauri::command]
pub fn set_app_repo(app: AppHandle, repo: String) -> Result<String, String> {
    app_updater::set_app_repo(&app, repo)
}
