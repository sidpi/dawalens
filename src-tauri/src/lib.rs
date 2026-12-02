mod app_updater;
mod camera;
mod commands;
mod db_bootstrap;
mod db_updater;
mod submissions;

use std::sync::Mutex;

use rusqlite::Connection;
use tauri::Manager;

pub struct AppState {
    /// Hot-swapped by db_updater after a verified release download.
    pub db: Mutex<Option<Connection>>,
    /// Kept ready for provider injection in the next phase.
    #[allow(dead_code)]
    pub http: reqwest::Client,
    pub db_path: std::path::PathBuf,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_store::Builder::default().build())
        .plugin(tauri_plugin_haptics::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(camera::init())
        .plugin(tauri_plugin_apk_installer::init())
        .setup(|app| {
            app_updater::clean_old_apks(app.handle()).map_err(std::io::Error::other)?;
            let db_path = db_bootstrap::bootstrap(app.handle()).map_err(std::io::Error::other)?;
            // No DB is bundled: first launch downloads it from dawalens-db.
            let db = if db_path.exists() {
                Some(Connection::open(&db_path).map_err(std::io::Error::other)?)
            } else {
                None
            };
            let http = reqwest::Client::builder()
                .build()
                .map_err(std::io::Error::other)?;
            app.manage(AppState {
                db: Mutex::new(db),
                http,
                db_path,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::analyze_strip,
            commands::search_medicine_manual,
            commands::get_db_stats,
            commands::save_settings,
            commands::load_settings,
            commands::get_db_manifest_url,
            commands::set_db_manifest_url,
            commands::check_db_updates,
            commands::download_full_db,
            commands::ensure_db_installed,
            commands::check_db_update,
            commands::download_full_database,
            commands::check_app_update,
            commands::download_and_install_app_update,
            commands::install_downloaded_update,
            commands::get_app_version,
            commands::get_app_repo,
            commands::set_app_repo,
            submissions::draft_submission_from_scan,
            submissions::preview_submission_artifacts,
            submissions::export_submission_files,
            submissions::create_submission_pr,
            submissions::count_saved_submissions,
            submissions::get_submission_settings,
            submissions::set_submission_settings,
            submissions::open_external_url,
            camera::capture_photo
        ])
        .run(tauri::generate_context!())
        .expect("error while running DawaLens");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_constructor_compiles() {
        let path = std::env::temp_dir().join("dawalens_state_smoke.db");
        let conn = Connection::open_in_memory().unwrap();
        let state = AppState {
            db: Mutex::new(Some(conn)),
            http: reqwest::Client::new(),
            db_path: path,
        };
        assert!(state.db.lock().is_ok());
    }
}
