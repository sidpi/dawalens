//! Copy the bundled SQLite database into app_data_dir before opening it.
//! Android serves bundled "resources" out of the APK, where they are not
//! readable as files, so the seed database is embedded in the binary instead.
//!
//! The 253k-row database compresses to ~25 MB, so the packaged seed is zstd and
//! is decompressed once, off the main thread, into `medicines.db.tmp` before an
//! atomic rename. `build.rs` decides which asset is embedded: if
//! `resources/medicines.db.zst` exists it wins over the raw database.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use tauri::Manager;

/// Seed database compiled into the app; identical on desktop and mobile.
/// Only embedded when no compressed seed exists, so the APK never carries
/// both the 119 MB database and its 25 MB zstd frame.
#[cfg(not(bundled_zst))]
pub const BUNDLED_DB: &[u8] = include_bytes!("../resources/medicines.db");
/// Version marker for the embedded seed database.
pub const BUNDLED_VERSION: &str = include_str!("../resources/db_version.txt");

/// Decompress a zstd frame into `writer`, streaming so the phone never holds
/// the 119 MB database in RAM.
pub fn decompress_into(zstd_bytes: &[u8], writer: &mut impl io::Write) -> Result<(), String> {
    let mut decoder =
        ruzstd::StreamingDecoder::new(zstd_bytes).map_err(|error| format!("zstd header: {error}"))?;
    io::copy(&mut decoder, writer).map_err(|error| format!("zstd stream: {error}"))?;
    Ok(())
}

fn refresh_needed(db_path: &Path, version_file: &Path, bundled_version: &str) -> bool {
    if !db_path.exists() {
        return true;
    }
    match fs::read_to_string(version_file) {
        Ok(local) => local.trim() != bundled_version.trim(),
        Err(_) => true,
    }
}

fn install_seed(
    app_data_dir: &Path,
    bundled_version: &str,
    write_seed: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<PathBuf, String> {
    fs::create_dir_all(app_data_dir).map_err(|error| error.to_string())?;
    let db_path = app_data_dir.join("medicines.db");
    let version_file = app_data_dir.join("db_version.txt");

    if !refresh_needed(&db_path, &version_file, bundled_version) {
        return Ok(db_path);
    }

    let temporary = app_data_dir.join("medicines.db.tmp");
    write_seed(&temporary)?;
    if db_path.exists() {
        // Windows rename refuses to replace an existing destination.
        fs::remove_file(&db_path).map_err(|error| error.to_string())?;
    }
    fs::rename(&temporary, &db_path).map_err(|error| error.to_string())?;
    fs::write(&version_file, bundled_version.as_bytes()).map_err(|error| error.to_string())?;
    Ok(db_path)
}

/// Seed from raw SQLite bytes (desktop builds, tests).
#[cfg_attr(bundled_zst, allow(dead_code))]
pub fn bootstrap_from_bytes(
    bundled_db: &[u8],
    bundled_version: &str,
    app_data_dir: &Path,
) -> Result<PathBuf, String> {
    install_seed(app_data_dir, bundled_version, |temporary| {
        fs::write(temporary, bundled_db).map_err(|error| error.to_string())
    })
}

/// Seed from a zstd frame, streamed to disk.
pub fn bootstrap_from_zst(
    zstd_bytes: &[u8],
    bundled_version: &str,
    app_data_dir: &Path,
) -> Result<PathBuf, String> {
    install_seed(app_data_dir, bundled_version, |temporary| {
        let mut file = File::create(temporary).map_err(|error| error.to_string())?;
        decompress_into(zstd_bytes, &mut file)
    })
}

/// Resolve the app data directory and seed the database into it.
pub fn bootstrap(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let app_data = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    #[cfg(bundled_zst)]
    {
        let zstd_bytes: &[u8] = include_bytes!("../resources/medicines.db.zst");
        bootstrap_from_zst(zstd_bytes, BUNDLED_VERSION, &app_data)
    }
    #[cfg(not(bundled_zst))]
    {
        bootstrap_from_bytes(BUNDLED_DB, BUNDLED_VERSION, &app_data)
    }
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

    #[cfg(not(bundled_zst))]
    #[test]
    fn embedded_database_is_a_sqlite_file() {
        assert!(BUNDLED_DB.starts_with(b"SQLite format 3\0"));
        assert!(!BUNDLED_VERSION.trim().is_empty());
    }

    #[cfg(bundled_zst)]
    #[test]
    fn compressed_seed_decodes_to_a_sqlite_file() {
        use std::io::Read;

        let bytes: &[u8] = include_bytes!("../resources/medicines.db.zst");
        assert_eq!(&bytes[0..4], &[0x28, 0xb5, 0x2f, 0xfd], "zstd magic");
        assert!(!BUNDLED_VERSION.trim().is_empty());

        let mut decoder = ruzstd::StreamingDecoder::new(bytes).unwrap();
        let mut head = [0u8; 16];
        decoder.read_exact(&mut head).unwrap();
        assert!(head.starts_with(b"SQLite format 3\0"));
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

        // Labels are now compared as text, so the old numeric "greater than"
        // rule cannot leave a stale 50-row database on the phone.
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
