package com.dawalens.stripreader

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.content.FileProvider
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File

/** Arguments of `installApk`: the absolute path of the downloaded APK. */
@InvokeArg
class InstallApkArgs {
  lateinit var path: String
}

/**
 * Hands a downloaded APK to Android's package installer through a
 * [FileProvider] content URI, so no `FileUriExposedException` is raised on
 * Android 8+.
 */
@TauriPlugin
class ApkInstallerPlugin(private val activity: Activity) : Plugin(activity) {

  @Command
  fun canInstallUnknownApps(invoke: Invoke) {
    val result = JSObject()
    result.put(
      "allowed",
      Build.VERSION.SDK_INT < Build.VERSION_CODES.O ||
        activity.packageManager.canRequestPackageInstalls()
    )
    invoke.resolve(result)
  }

  @Command
  fun installApk(invoke: Invoke) {
    val path = try {
      invoke.parseArgs(InstallApkArgs::class.java).path
    } catch (error: Exception) {
      invoke.reject("Missing APK path")
      return
    }

    val apkFile = File(path)
    if (!apkFile.exists()) {
      invoke.reject("APK not found: $path")
      return
    }

    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
      !activity.packageManager.canRequestPackageInstalls()
    ) {
      val settings = Intent(
        Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
        Uri.parse("package:${activity.packageName}")
      )
      settings.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
      activity.startActivity(settings)
      invoke.resolve(
        JSObject().apply {
          put("status", "permission_required")
          put(
            "message",
            "Allow 'Install unknown apps' for DawaLens, then tap Install again."
          )
        }
      )
      return
    }

    val contentUri = FileProvider.getUriForFile(
      activity,
      "${activity.packageName}.fileprovider",
      apkFile
    )
    val intent = Intent(Intent.ACTION_VIEW).apply {
      setDataAndType(contentUri, "application/vnd.android.package-archive")
      addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
      addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
    activity.startActivity(intent)
    invoke.resolve(
      JSObject().apply {
        put("status", "installer_launched")
        put("message", "Android installer opened")
      }
    )
  }
}
