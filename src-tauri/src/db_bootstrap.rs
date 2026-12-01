//! Copy the bundled SQLite database into app_data_dir before opening it.
//! Android serves bundled "resources" out of the APK, where they are not
//! readable as files, so the seed database is embedded in the binary instead.

use std::fs;
use std::path::{Path, PathBuf};

use tauri::Manager;

/// Seed database compiled into the app; identical on desktop and mobile.
pub const BUNDLED_DB: &[u8] = include_bytes!("../resources/medicines.db");
/// Version marker for the embedded seed database.
pub const BUNDLED_VERSION: &str = include_str!("../resources/db_version.txt");

fn version_gt(bundled: &str, local: &str) -> bool {
    let parse = |value: &str| {
        value
            .trim()
            .split('.')
            .map(|part| part.trim().parse::<u64>().unwrap_or(0))
            .collect::<Vec<_>>()
    };
    let (bundled, local) = (parse(bundled), parse(local));
    for index in 0..bundled.len().max(local.len()) {
        let left = bundled.get(index).copied().unwrap_or(0);
        let right = local.get(index).copied().unwrap_or(0);
        if left != right {
            return left > right;
        }
    }
    false
}

/// Resolve the app data directory and seed the database into it.
pub fn bootstrap(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let app_data = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    bootstrap_from_bytes(BUNDLED_DB, BUNDLED_VERSION, &app_data)
}

/// Fresh install copies the DB; a newer bundled version replaces the old one.
pub fn bootstrap_from_bytes(
    bundled_db: &[u8],
    bundled_version: &str,
    app_data_dir: &Path,
) -> Result<PathBuf, String> {
    fs::create_dir_all(app_data_dir).map_err(|error| error.to_string())?;
    let db_path = app_data_dir.join("medicines.db");
    let local_version_file = app_data_dir.join("db_version.txt");

    let local_version = fs::read_to_string(&local_version_file).unwrap_or_default();

    if !db_path.exists() || version_gt(bundled_version, &local_version) {
        let temporary = app_data_dir.join("medicines.db.tmp");
        fs::write(&temporary, bundled_db).map_err(|error| error.to_string())?;
        if db_path.exists() {
            // Windows rename refuses to replace an existing destination.
            fs::remove_file(&db_path).map_err(|error| error.to_string())?;
        }
        fs::rename(&temporary, &db_path).map_err(|error| error.to_string())?;
        fs::write(&local_version_file, bundled_version.as_bytes())
            .map_err(|error| error.to_string())?;
    }
    Ok(db_path)
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    struct Fixture {
        root: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "dawalens_bootstrap_{}_{}",
                std::process::id(),
                nanos
            ));
            fs::create_dir_all(&root).unwrap();
            Self { root }
        }

        fn app_data(&self) -> PathBuf {
            self.root.join("app_data")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn embedded_database_is_a_sqlite_file() {
        assert!(BUNDLED_DB.starts_with(b"SQLite format 3\0"));
        assert!(!BUNDLED_VERSION.trim().is_empty());
    }

    #[test]
    fn fresh_install_copies_bundled_database() {
        let fixture = Fixture::new();

        let copied =
            bootstrap_from_bytes(b"fresh-db", "1", &fixture.app_data()).unwrap();

        assert_eq!(fs::read(copied).unwrap(), b"fresh-db");
        assert_eq!(
            fs::read_to_string(fixture.app_data().join("db_version.txt")).unwrap(),
            "1"
        );
    }

    #[test]
    fn newer_bundled_version_replaces_local_database() {
        let fixture = Fixture::new();
        fs::create_dir_all(fixture.app_data()).unwrap();
        fs::write(fixture.app_data().join("medicines.db"), b"old-db").unwrap();
        fs::write(fixture.app_data().join("db_version.txt"), "1").unwrap();

        let copied = bootstrap_from_bytes(b"new-db", "2", &fixture.app_data()).unwrap();

        assert_eq!(fs::read(copied).unwrap(), b"new-db");
    }

    #[test]
    fn same_version_keeps_existing_database() {
        let fixture = Fixture::new();
        fs::create_dir_all(fixture.app_data()).unwrap();
        fs::write(fixture.app_data().join("medicines.db"), b"keep-me").unwrap();
        fs::write(fixture.app_data().join("db_version.txt"), "1").unwrap();

        let copied = bootstrap_from_bytes(b"new-db", "1", &fixture.app_data()).unwrap();

        assert_eq!(fs::read(copied).unwrap(), b"keep-me");
    }
}
