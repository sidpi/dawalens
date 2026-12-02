//! Minimal bridge to Android's package installer.
//!
//! The Kotlin plugin (`ApkInstallerPlugin.kt`) lives in the app module next to
//! `StripCameraPlugin`, so this crate carries no Gradle module of its own: it
//! only registers the handle on Android and calls its `installApk` command.
//! Desktop builds are no-op stubs so `cargo check`/`cargo test` stay green.

use serde::{Deserialize, Serialize};
#[cfg(not(target_os = "android"))]
use tauri::plugin::TauriPlugin;
#[cfg(not(target_os = "android"))]
use tauri::Runtime;

/// Mirrors what `ApkInstallerPlugin.installApk` resolves with.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct InstallOutcome {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub message: String,
}

#[cfg(target_os = "android")]
mod android {
    use super::InstallOutcome;
    use tauri::plugin::{Builder, PluginHandle};
    use tauri::{Manager, Runtime};

    struct InstallerHandle<R: Runtime>(PluginHandle<R>);

    pub fn init<R: Runtime>() -> tauri::plugin::TauriPlugin<R> {
        Builder::<R>::new("apk-installer")
            .setup(|app, api| {
                let handle = api.register_android_plugin(
                    "com.dawalens.stripreader",
                    "ApkInstallerPlugin",
                )?;
                app.manage(InstallerHandle(handle));
                Ok(())
            })
            .build()
    }

    /// `run_mobile_plugin` blocks on the activity, so callers run it inside
    /// `spawn_blocking`.
    pub fn request_install<R: Runtime>(
        app: &tauri::AppHandle<R>,
        path: &str,
    ) -> Result<InstallOutcome, String> {
        let handle = app.state::<InstallerHandle<R>>();
        handle
            .0
            .run_mobile_plugin::<InstallOutcome>("installApk", serde_json::json!({ "path": path }))
            .map_err(|error| error.to_string())
    }
}

#[cfg(target_os = "android")]
pub use android::{init, request_install};

#[cfg(not(target_os = "android"))]
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    tauri::plugin::Builder::<R>::new("apk-installer").build()
}

#[cfg(not(target_os = "android"))]
pub fn request_install<R: Runtime>(
    app: &tauri::AppHandle<R>,
    path: &str,
) -> Result<InstallOutcome, String> {
    let _ = (app, path);
    Err("APK installation is only available on Android.".to_string())
}
