package com.dawalens.stripreader

import android.app.Activity
import android.content.Intent
import androidx.activity.result.ActivityResult
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

/**
 * Bridges the webview to [CameraCaptureActivity].
 *
 * `capture` resolves with `{ path }` on success and with `{ reason }` when the
 * camera could not be used; a plain cancel resolves with `{}` so the UI can
 * simply stay where it is.
 */
/** `preferTorch` comes from the Rust command; any malformed payload means off. */
private class CaptureArgs {
  var preferTorch: Boolean = false
}

@TauriPlugin
class StripCameraPlugin(private val activity: Activity) : Plugin(activity) {

  @Command
  fun capture(invoke: Invoke) {
    val preferTorch = try {
      invoke.parseArgs(CaptureArgs::class.java).preferTorch
    } catch (error: Exception) {
      false
    }
    val intent = Intent(activity, CameraCaptureActivity::class.java)
    intent.putExtra(CameraCaptureActivity.EXTRA_PREFER_TORCH, preferTorch)
    startActivityForResult(invoke, intent, "onCaptured")
  }

  @ActivityCallback
  private fun onCaptured(invoke: Invoke, result: ActivityResult) {
    val data = result.data
    if (result.resultCode == Activity.RESULT_OK) {
      val path = data?.getStringExtra(CameraCaptureActivity.EXTRA_PATH)
      if (path.isNullOrEmpty()) {
        invoke.resolve(JSObject().apply { put("reason", "The camera returned no photo.") })
        return
      }
      invoke.resolve(JSObject().apply { put("path", path) })
      return
    }

    val reason = data?.getStringExtra(CameraCaptureActivity.EXTRA_ERROR)
    invoke.resolve(JSObject().apply { if (!reason.isNullOrEmpty()) put("reason", reason) })
  }
}
