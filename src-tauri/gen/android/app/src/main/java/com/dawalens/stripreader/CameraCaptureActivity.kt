package com.dawalens.stripreader

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Bundle
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.ImageCapture
import androidx.camera.core.ImageCaptureException
import androidx.camera.core.TorchState
import androidx.camera.view.CameraController
import androidx.camera.view.LifecycleCameraController
import androidx.camera.view.PreviewView
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import java.io.File

/**
 * Full-screen in-app camera for capturing a medicine strip.
 *
 * Every control is sized in dp and padded with the real window insets, so the
 * buttons never sit under the gesture bar or the notch (the bug that made the
 * old third-party camera plugin unusable). The torch toggle only appears when
 * the device actually has a flash unit.
 */
class CameraCaptureActivity : ComponentActivity() {

  companion object {
    const val EXTRA_PATH = "path"
    const val EXTRA_ERROR = "error"
    /** Start with the torch already on (the "Too Dark" recovery action). */
    const val EXTRA_PREFER_TORCH = "prefer_torch"
  }

  private lateinit var previewView: PreviewView
  private lateinit var controls: LinearLayout
  private lateinit var torchButton: TextView
  private lateinit var shutter: TextView
  private var controller: LifecycleCameraController? = null
  private var torchOn = false
  private var busy = false
  private var preferTorch = false

  private val idleBackground = Color.parseColor("#99000000")
  private val accentColor = Color.parseColor("#0A5C34")
  private val torchOnColor = Color.parseColor("#B45309")

  private val cameraPermission =
    registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
      if (granted) {
        startPreview()
      } else {
        fail("Camera permission is needed to read a strip.")
      }
    }

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    preferTorch = intent.getBooleanExtra(EXTRA_PREFER_TORCH, false)
    setContentView(buildLayout())

    if (ContextCompat.checkSelfPermission(this, Manifest.permission.CAMERA) ==
      PackageManager.PERMISSION_GRANTED
    ) {
      startPreview()
    } else {
      cameraPermission.launch(Manifest.permission.CAMERA)
    }
  }

  override fun onDestroy() {
    controller?.unbind()
    controller = null
    super.onDestroy()
  }

  // ------------------------------------------------------------------ ui

  private fun buildLayout(): View {
    val root = FrameLayout(this).apply { setBackgroundColor(Color.BLACK) }

    previewView = PreviewView(this).apply {
      layoutParams = FrameLayout.LayoutParams(
        ViewGroup.LayoutParams.MATCH_PARENT,
        ViewGroup.LayoutParams.MATCH_PARENT
      )
      scaleType = PreviewView.ScaleType.FILL_CENTER
    }
    root.addView(previewView)

    val guideWidth = (resources.displayMetrics.widthPixels * 0.86f).toInt()
    val guide = View(this).apply {
      layoutParams = FrameLayout.LayoutParams(
        guideWidth,
        (guideWidth * 0.55f).toInt(),
        Gravity.CENTER
      )
      background = GradientDrawable().apply {
        setColor(Color.parseColor("#1AFFFFFF"))
        setCornerRadius(dp(18).toFloat())
        setStroke(dp(3), Color.parseColor("#E8F0E8"), dp(12).toFloat(), dp(10).toFloat())
      }
    }
    root.addView(guide)

    controls = LinearLayout(this).apply {
      orientation = LinearLayout.VERTICAL
      layoutParams = FrameLayout.LayoutParams(
        ViewGroup.LayoutParams.MATCH_PARENT,
        ViewGroup.LayoutParams.MATCH_PARENT
      )
    }
    controls.addView(buildTopRow())
    controls.addView(
      View(this),
      LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f)
    )
    controls.addView(buildBottomControls())
    root.addView(controls)

    ViewCompat.setOnApplyWindowInsetsListener(root) { _, insets ->
      val bars = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
      )
      controls.setPadding(
        bars.left + dp(16),
        bars.top + dp(12),
        bars.right + dp(16),
        bars.bottom + dp(12)
      )
      insets
    }

    return root
  }

  private fun buildTopRow(): View {
    val row = LinearLayout(this).apply {
      orientation = LinearLayout.HORIZONTAL
      gravity = Gravity.CENTER_VERTICAL
    }
    val close = pill("Close", idleBackground, 18f).apply {
      setOnClickListener { cancel() }
    }
    torchButton = pill("Torch off", idleBackground, 18f).apply {
      visibility = View.GONE
      setOnClickListener { toggleTorch() }
    }

    row.addView(
      close,
      LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, dp(52))
    )
    row.addView(View(this), LinearLayout.LayoutParams(0, dp(1), 1f))
    row.addView(
      torchButton,
      LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, dp(52))
    )
    return row
  }

  private fun buildBottomControls(): View {
    val column = LinearLayout(this).apply {
      orientation = LinearLayout.VERTICAL
      gravity = Gravity.CENTER_HORIZONTAL
    }

    val hint = TextView(this).apply {
      text = "Place the strip inside the box, then tap Take photo."
      setTextColor(Color.WHITE)
      setTextSize(TypedValue.COMPLEX_UNIT_SP, 17f)
      gravity = Gravity.CENTER
      setShadowLayer(6f, 0f, 2f, Color.BLACK)
      setPadding(dp(8), dp(8), dp(8), dp(14))
    }

    shutter = pill("Take photo", accentColor, 24f).apply {
      setPadding(dp(20), 0, dp(20), 0)
      isEnabled = false
      alpha = 0.6f
      setOnClickListener { takePhoto() }
    }

    column.addView(
      hint,
      LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT)
    )
    column.addView(
      shutter,
      LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(78))
    )
    return column
  }

  private fun pill(label: String, background: Int, sizeSp: Float): TextView =
    TextView(this).apply {
      text = label
      gravity = Gravity.CENTER
      setTextColor(Color.WHITE)
      setTextSize(TypedValue.COMPLEX_UNIT_SP, sizeSp)
      setTypeface(typeface, Typeface.BOLD)
      setPadding(dp(22), 0, dp(22), 0)
      setBackground(rounded(background))
    }

  private fun rounded(color: Int): GradientDrawable = GradientDrawable().apply {
    setColor(color)
    setCornerRadius(dp(18).toFloat())
    setStroke(dp(2), Color.parseColor("#B3FFFFFF"))
  }

  private fun dp(value: Int): Int = (value * resources.displayMetrics.density).toInt()

  // --------------------------------------------------------------- camera

  private fun startPreview() {
    val camera = LifecycleCameraController(this).apply {
      setEnabledUseCases(CameraController.IMAGE_CAPTURE)
    }
    controller = camera
    previewView.controller = camera
    camera.bindToLifecycle(this)

    // Only offer the torch when the bound camera reports a flash unit.
    refreshTorchAvailability()

    camera.torchState.observe(this) { state ->
      torchOn = state == TorchState.ON
      torchButton.text = if (torchOn) "Torch on" else "Torch off"
      torchButton.setBackground(rounded(if (torchOn) torchOnColor else idleBackground))
    }

    shutter.isEnabled = true
    shutter.alpha = 1f
  }

  /** `cameraInfo` is only populated once the controller has opened the camera. */
  private fun refreshTorchAvailability(attempt: Int = 0) {
    val info = controller?.cameraInfo
    if (info != null) {
      val hasFlash = info.hasFlashUnit()
      torchButton.visibility = if (hasFlash) View.VISIBLE else View.GONE
      if (hasFlash && preferTorch) {
        preferTorch = false
        controller?.cameraControl?.enableTorch(true)
      }
      return
    }
    if (attempt < 6) {
      previewView.postDelayed({ refreshTorchAvailability(attempt + 1) }, 250L)
    }
  }

  private fun toggleTorch() {
    val control = controller?.cameraControl ?: return
    control.enableTorch(!torchOn)
  }

  private fun takePhoto() {
    if (busy) return
    val camera = controller ?: return
    busy = true
    shutter.isEnabled = false
    shutter.text = "Saving…"

    val file = File(cacheDir, "strip-${System.currentTimeMillis()}.jpg")
    val options = ImageCapture.OutputFileOptions.Builder(file).build()
    camera.takePicture(
      options,
      ContextCompat.getMainExecutor(this),
      object : ImageCapture.OnImageSavedCallback {
        override fun onImageSaved(outputFileResults: ImageCapture.OutputFileResults) {
          setResult(RESULT_OK, Intent().putExtra(EXTRA_PATH, file.absolutePath))
          finish()
        }

        override fun onError(exception: ImageCaptureException) {
          busy = false
          shutter.isEnabled = true
          shutter.text = "Take photo"
          Toast.makeText(
            this@CameraCaptureActivity,
            "Could not take the photo. Please try again.",
            Toast.LENGTH_LONG
          ).show()
        }
      }
    )
  }

  private fun cancel() {
    setResult(RESULT_CANCELED)
    finish()
  }

  private fun fail(message: String) {
    setResult(RESULT_CANCELED, Intent().putExtra(EXTRA_ERROR, message))
    finish()
  }
}
