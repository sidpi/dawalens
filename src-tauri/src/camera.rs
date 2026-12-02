//! In-app camera capture.
//!
//! The capture UI is a small Android activity (`CameraCaptureActivity`) built on
//! CameraX: live preview, torch toggle and a single capture button laid out with
//! dp + window insets. It is bridged back into the app through a Tauri mobile
//! plugin, so the webview receives the JPEG as base64 like any gallery photo.

use serde::Deserialize;

#[cfg(target_os = "android")]
use tauri::plugin::PluginHandle;
use tauri::plugin::{Builder, TauriPlugin};
use tauri::Runtime;

/// Mirrors what `StripCameraPlugin.onCaptured` resolves with.
#[derive(Debug, Deserialize)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
struct CaptureResponse {
    path: Option<String>,
    reason: Option<String>,
}

#[cfg(target_os = "android")]
struct CameraHandle<R: Runtime>(PluginHandle<R>);

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::<R>::new("strip-camera")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            {
                use tauri::Manager;
                let handle = api.register_android_plugin(
                    "com.dawalens.stripreader",
                    "StripCameraPlugin",
                )?;
                app.manage(CameraHandle(handle));
            }
            #[cfg(not(target_os = "android"))]
            {
                let _ = (app, api);
            }
            Ok(())
        })
        .build()
}

/// Opens the in-app camera and returns the photo as base64 JPEG.
///
/// `prefer_torch` starts the viewfinder with the torch already on (used by the
/// "Too Dark" coaching action); the user can still toggle it off.
/// `Ok(None)` means the user closed the camera without taking a photo.
#[tauri::command]
pub async fn capture_photo(
    app: tauri::AppHandle,
    prefer_torch: Option<bool>,
) -> Result<Option<String>, String> {
    #[cfg(target_os = "android")]
    {
        use base64::Engine as _;
        use tauri::Manager as _;

        // `run_mobile_plugin` blocks until the activity returns, so keep it off
        // the async worker threads.
        let handle_app = app.clone();
        let payload = serde_json::json!({ "preferTorch": prefer_torch.unwrap_or(false) });
        let response = tauri::async_runtime::spawn_blocking(move || {
            let handle = handle_app.state::<CameraHandle<tauri::Wry>>();
            handle
                .0
                .run_mobile_plugin::<CaptureResponse>("capture", payload)
        })
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| format!("camera unavailable: {error}"))?;

        if let Some(path) = response.path {
            let bytes = std::fs::read(&path)
                .map_err(|error| format!("photo could not be read: {error}"))?;
            let _ = std::fs::remove_file(&path);
            return Ok(Some(
                base64::engine::general_purpose::STANDARD.encode(bytes),
            ));
        }
        if let Some(reason) = response.reason {
            return Err(reason);
        }
        Ok(None)
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, prefer_torch);
        Err("The in-app camera is only available in the phone app.".to_string())
    }
}
