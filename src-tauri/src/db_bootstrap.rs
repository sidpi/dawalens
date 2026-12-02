//! Resolve the app data directory. The database itself is downloaded from the
//! `dawalens-db` GitHub Release by `db_updater`; no DB is bundled in the app.

use std::fs;
use std::path::PathBuf;

#[cfg(test)]
use std::fs::File;
#[cfg(test)]
use std::io;
#[cfg(test)]
use std::path::Path;

use tauri::Manager;

/// Streaming pure-Rust zstd decoder used by the release downloader.
#[cfg(test)]
pub fn decompress_into(zstd_bytes: &[u8], writer: &mut impl io::Write) -> Result<(), String> {
    let mut decoder =
        ruzstd::StreamingDecoder::new(zstd_bytes).map_err(|error| format!("zstd header: {error}"))?;
    io::copy(&mut decoder, writer).map_err(|error| format!("zstd stream: {error}"))?;
    Ok(())
}

#[cfg(test)]
fn refresh_needed(db_path: &Path, version_file: &Path, version: &str) -> bool {
    if !db_path.exists() {
        return true;
    }
    match fs::read_to_string(version_file) {
        Ok(local) => local.trim() != version.trim(),
        Err(_) => true,
    }
}

#[cfg(test)]
fn install_seed(
    app_data_dir: &Path,
    version: &str,
    write_seed: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<PathBuf, String> {
    fs::create_dir_all(app_data_dir).map_err(|error| error.to_string())?;
    let db_path = app_data_dir.join("medicines.db");
    let version_file = app_data_dir.join("db_version.txt");

    if !refresh_needed(&db_path, &version_file, version) {
        return Ok(db_path);
    }

    let temporary = app_data_dir.join("medicines.db.tmp");
    write_seed(&temporary)?;
    if db_path.exists() {
        fs::remove_file(&db_path).map_err(|error| error.to_string())?;
    }
    fs::rename(&temporary, &db_path).map_err(|error| error.to_string())?;
    fs::write(&version_file, version.as_bytes()).map_err(|error| error.to_string())?;
    Ok(db_path)
}

/// Seed from raw SQLite bytes (tests / manual install only).
#[cfg(test)]
pub fn bootstrap_from_bytes(
    bytes: &[u8],
    version: &str,
    app_data_dir: &Path,
) -> Result<PathBuf, String> {
    install_seed(app_data_dir, version, |temporary| {
        fs::write(temporary, bytes).map_err(|error| error.to_string())
    })
}

/// Seed from a zstd frame, streamed to disk.
#[cfg(test)]
pub fn bootstrap_from_zst(
    zstd_bytes: &[u8],
    version: &str,
    app_data_dir: &Path,
) -> Result<PathBuf, String> {
    install_seed(app_data_dir, version, |temporary| {
        let mut file = File::create(temporary).map_err(|error| error.to_string())?;
        decompress_into(zstd_bytes, &mut file)
    })
}

/// Resolve the path where the downloaded database lives.
pub fn bootstrap(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let app_data = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    fs::create_dir_all(&app_data).map_err(|error| error.to_string())?;
    Ok(app_data.join("medicines.db"))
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
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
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
    fn fresh_install_copies_bundled_database() {
        let fixture = Fixture::new();
        let copied = bootstrap_from_bytes(b"fresh-db", "1", &fixture.app_data()).unwrap();
        assert_eq!(fs::read(copied).unwrap(), b"fresh-db");
        assert_eq!(
            fs::read_to_string(fixture.app_data().join("db_version.txt")).unwrap(),
            "1"
        );
    }

    #[test]
    fn a_new_version_label_replaces_the_database() {
        let fixture = Fixture::new();
        fs::create_dir_all(fixture.app_data()).unwrap();
        fs::write(fixture.app_data().join("medicines.db"), b"old-db").unwrap();
        fs::write(fixture.app_data().join("db_version.txt"), "v3-kaggle-253k").unwrap();
        let copied =
            bootstrap_from_bytes(b"new-db", "v4-next-build", &fixture.app_data()).unwrap();
        assert_eq!(fs::read(copied).unwrap(), b"new-db");
    }

    #[test]
    fn same_version_keeps_existing_database() {
        let fixture = Fixture::new();
        fs::create_dir_all(fixture.app_data()).unwrap();
        fs::write(fixture.app_data().join("medicines.db"), b"keep-me").unwrap();
        fs::write(fixture.app_data().join("db_version.txt"), "v3-kaggle-253k\n").unwrap();
        let copied =
            bootstrap_from_bytes(b"new-db", "v3-kaggle-253k", &fixture.app_data()).unwrap();
        assert_eq!(fs::read(copied).unwrap(), b"keep-me");
    }

    #[test]
    fn a_broken_frame_is_an_error_not_a_corrupt_database() {
        let fixture = Fixture::new();
        assert!(bootstrap_from_zst(b"not-zstd", "z1", &fixture.app_data()).is_err());
        assert!(!fixture.app_data().join("medicines.db").exists());
    }
}
