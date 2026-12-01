mod camera;
mod commands;
mod db_bootstrap;

use std::sync::Mutex;

use rusqlite::Connection;
use tauri::Manager;

pub struct AppState {
    pub db: Mutex<Connection>,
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
        .plugin(camera::init())
        .setup(|app| {
            let db_path = db_bootstrap::bootstrap(app.handle()).map_err(std::io::Error::other)?;
            let db = Connection::open(&db_path).map_err(std::io::Error::other)?;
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
            db: Mutex::new(conn),
            http: reqwest::Client::new(),
            db_path: path,
        };
        assert!(state.db.lock().is_ok());
    }
}
