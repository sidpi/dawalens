fn main() {
    // Pick the packaged seed database: the zstd frame wins when db-builder
    // produced one, so the APK carries ~25 MB instead of ~119 MB.
    println!("cargo:rustc-check-cfg=cfg(bundled_zst)");
    println!("cargo:rerun-if-changed=resources/medicines.db.zst");
    println!("cargo:rerun-if-changed=resources/medicines.db");
    println!("cargo:rerun-if-changed=resources/db_version.txt");
    if std::path::Path::new("resources/medicines.db.zst").exists() {
        println!("cargo:rustc-cfg=bundled_zst");
    }
    tauri_build::build()
}
