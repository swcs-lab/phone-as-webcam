package dev.phoneaswebcam.sender

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.Matrix
import android.graphics.RectF
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.params.StreamConfigurationMap
import android.media.Image
import android.media.ImageReader
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.util.Size
import android.view.Gravity
import android.view.Surface
import android.view.TextureView
import android.view.ViewGroup
import android.widget.Button
import android.widget.FrameLayout
import android.widget.TextView
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.MultiFormatReader
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.common.HybridBinarizer
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.abs

/**
 * Minimal Camera2 + ZXing QR scanner for the desktop pairing offer.
 * Uses the camera permission already required by the sender; releases the
 * camera as soon as a QR code is decoded or the activity is left.
 */
class QrScannerActivity : Activity() {
    private lateinit var textureView: TextureView
    private lateinit var hintView: TextView
    private var cameraDevice: CameraDevice? = null
    private var captureSession: CameraCaptureSession? = null
    private var imageReader: ImageReader? = null
    private var previewSurface: Surface? = null
    private var backgroundThread: HandlerThread? = null
    private var backgroundHandler: Handler? = null
    private var previewSize = Size(1280, 720)
    private val cameraLock = Any()
    private val reader = MultiFormatReader().apply {
        setHints(
            mapOf(
                DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE),
                DecodeHintType.TRY_HARDER to true,
            ),
        )
    }
    private val done = AtomicBoolean(false)
    @Volatile private var active = false
    private val decoding = AtomicBoolean(false)
    @Volatile private var lastDecodeMs = 0L

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val root = FrameLayout(this).apply {
            setBackgroundColor(Color.BLACK)
            layoutParams = ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            )
        }
        textureView = TextureView(this).apply {
            layoutParams = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            )
            surfaceTextureListener = object : TextureView.SurfaceTextureListener {
                override fun onSurfaceTextureAvailable(surface: SurfaceTexture, width: Int, height: Int) {
                    if (active && !done.get()) openCamera(width, height)
                }

                override fun onSurfaceTextureSizeChanged(surface: SurfaceTexture, width: Int, height: Int) {
                    configureTransform(width, height)
                }

                override fun onSurfaceTextureDestroyed(surface: SurfaceTexture): Boolean {
                    closeCamera()
                    return true
                }

                override fun onSurfaceTextureUpdated(surface: SurfaceTexture) {}
            }
        }
        root.addView(textureView)
        hintView = TextView(this).apply {
            text = "Point the camera at the QR code shown in phone-as-webcam on the desktop"
            setTextColor(Color.WHITE)
            textSize = 15f
            gravity = Gravity.CENTER
            setPadding(24, 36, 24, 24)
            layoutParams = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.TOP,
            )
        }
        root.addView(hintView)
        val cancel = Button(this).apply {
            text = getString(R.string.cancel)
            isAllCaps = false
            setOnClickListener { finish() }
            layoutParams = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL,
            ).apply { bottomMargin = 48 }
        }
        root.addView(cancel)
        setContentView(root)

        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            hintView.text = "Camera permission is required to scan the QR code."
        } else {
            startBackgroundThread()
        }
    }

    private fun startBackgroundThread() {
        val thread = HandlerThread("pw-qr-scanner")
        thread.start()
        backgroundThread = thread
        backgroundHandler = Handler(thread.looper)
    }

    private fun openCamera(viewWidth: Int, viewHeight: Int) {
        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) return
        val manager = getSystemService(CAMERA_SERVICE) as CameraManager
        try {
            val cameraId = chooseBackCamera(manager)
            val characteristics = manager.getCameraCharacteristics(cameraId)
            val map = characteristics.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
            previewSize = choosePreviewSize(map)
            configureTransform(viewWidth, viewHeight)
            if (backgroundHandler == null) startBackgroundThread()
            manager.openCamera(cameraId, cameraStateCallback, backgroundHandler)
        } catch (t: Throwable) {
            hintView.text = "Could not open the camera: ${t.javaClass.simpleName}"
        }
    }

    private fun chooseBackCamera(manager: CameraManager): String {
        val ids = manager.cameraIdList
        return ids.firstOrNull { id ->
            manager.getCameraCharacteristics(id).get(CameraCharacteristics.LENS_FACING) ==
                CameraCharacteristics.LENS_FACING_BACK
        } ?: ids.first()
    }

    private fun choosePreviewSize(map: StreamConfigurationMap?): Size {
        val sizes = map?.getOutputSizes(SurfaceTexture::class.java)?.toList().orEmpty()
        if (sizes.isEmpty()) return Size(1280, 720)
        val preferred = listOf(1280 to 720, 960 to 720, 1024 to 768, 800 to 600, 640 to 480)
        for ((w, h) in preferred) {
            sizes.firstOrNull { it.width == w && it.height == h }?.let { return it }
        }
        return sizes.minByOrNull { abs(it.width - 1280) + abs(it.height - 720) } ?: Size(1280, 720)
    }

    private fun configureTransform(viewWidth: Int, viewHeight: Int) {
        if (viewWidth == 0 || viewHeight == 0) return
        // Standard Camera2 TextureView transform: TextureView already applies
        // sensor orientation; only compensate for display rotation.
        val rotation = windowManager.defaultDisplay.rotation
        val matrix = Matrix()
        val viewRect = RectF(0f, 0f, viewWidth.toFloat(), viewHeight.toFloat())
        val bufferRect = RectF(0f, 0f, previewSize.height.toFloat(), previewSize.width.toFloat())
        val centerX = viewRect.centerX()
        val centerY = viewRect.centerY()
        if (rotation == Surface.ROTATION_90 || rotation == Surface.ROTATION_270) {
            bufferRect.offset(centerX - bufferRect.centerX(), centerY - bufferRect.centerY())
            matrix.setRectToRect(viewRect, bufferRect, Matrix.ScaleToFit.FILL)
            val scale = maxOf(
                viewHeight.toFloat() / previewSize.height,
                viewWidth.toFloat() / previewSize.width,
            )
            matrix.postScale(scale, scale, centerX, centerY)
            matrix.postRotate((90 * (rotation - 2)).toFloat(), centerX, centerY)
        } else if (rotation == Surface.ROTATION_180) {
            matrix.postRotate(180f, centerX, centerY)
        }
        textureView.setTransform(matrix)
    }

    private val cameraStateCallback = object : CameraDevice.StateCallback() {
        override fun onOpened(camera: CameraDevice) {
            val keep = synchronized(cameraLock) {
                if (!active || done.get() || isFinishing || isDestroyed) {
                    false
                } else {
                    cameraDevice = camera
                    true
                }
            }
            if (!keep) {
                runCatching { camera.close() }
                return
            }
            createSession()
        }

        override fun onDisconnected(camera: CameraDevice) {
            synchronized(cameraLock) {
                if (cameraDevice === camera) cameraDevice = null
            }
            runCatching { camera.close() }
        }

        override fun onError(camera: CameraDevice, error: Int) {
            synchronized(cameraLock) {
                if (cameraDevice === camera) cameraDevice = null
            }
            runCatching { camera.close() }
            if (done.get()) return
            runOnUiThread {
                hintView.text = if (error == ERROR_CAMERA_IN_USE || error == ERROR_MAX_CAMERAS_IN_USE) {
                    "Camera is busy — stop sending or disconnect, then scan again."
                } else {
                    "Camera error ($error)"
                }
            }
        }
    }

    private fun createSession() {
        val camera = synchronized(cameraLock) {
            if (done.get()) null else cameraDevice
        } ?: return
        val handler = backgroundHandler ?: return
        try {
            val texture = textureView.surfaceTexture ?: return
            texture.setDefaultBufferSize(previewSize.width, previewSize.height)
            val surface = Surface(texture)
            val reader = ImageReader.newInstance(
                previewSize.width,
                previewSize.height,
                android.graphics.ImageFormat.YUV_420_888,
                2,
            )
            val assigned = synchronized(cameraLock) {
                if (done.get() || cameraDevice !== camera) {
                    false
                } else {
                    previewSurface = surface
                    imageReader = reader
                    true
                }
            }
            if (!assigned) {
                runCatching { reader.close() }
                runCatching { surface.release() }
                return
            }
            reader.setOnImageAvailableListener({ imageReader ->
                val image = try {
                    imageReader.acquireLatestImage()
                } catch (_: Throwable) {
                    null
                }
                if (image != null) {
                    try {
                        decodeImage(image)
                    } finally {
                        image.close()
                    }
                }
            }, handler)
            val targets = listOf(surface, reader.surface)
            @Suppress("DEPRECATION")
            camera.createCaptureSession(targets, object : CameraCaptureSession.StateCallback() {
                override fun onConfigured(session: CameraCaptureSession) {
                    val device = synchronized(cameraLock) {
                        if (done.get() || cameraDevice !== camera) {
                            null
                        } else {
                            captureSession = session
                            camera
                        }
                    }
                    if (device == null) {
                        runCatching { session.close() }
                        return
                    }
                    try {
                        val request = device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW)
                        request.addTarget(surface)
                        request.addTarget(reader.surface)
                        request.set(
                            CaptureRequest.CONTROL_AF_MODE,
                            CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE,
                        )
                        session.setRepeatingRequest(request.build(), null, handler)
                    } catch (_: Throwable) {
                        if (!done.get()) {
                            runOnUiThread { hintView.text = "Could not start camera preview." }
                        }
                    }
                }

                override fun onConfigureFailed(session: CameraCaptureSession) {
                    if (!done.get()) {
                        runOnUiThread { hintView.text = "Camera preview configuration failed." }
                    }
                }
            }, handler)
        } catch (_: Throwable) {
            if (!done.get()) {
                runOnUiThread { hintView.text = "Could not start camera scanning." }
            }
        }
    }

    private fun decodeImage(image: Image) {
        if (done.get()) return
        val now = System.currentTimeMillis()
        if (now - lastDecodeMs < 150L) return
        if (!decoding.compareAndSet(false, true)) return
        lastDecodeMs = now
        try {
            val plane = image.planes.firstOrNull() ?: return
            val width = image.width
            val height = image.height
            val buffer = plane.buffer
            val rowStride = plane.rowStride
            val pixelStride = maxOf(1, plane.pixelStride)
            val data = ByteArray(width * height)
            buffer.rewind()
            val row = ByteArray(rowStride)
            for (y in 0 until height) {
                val offset = y * rowStride
                if (offset + width > buffer.limit()) break
                buffer.position(offset)
                val copyLen = minOf(rowStride, buffer.remaining())
                buffer.get(row, 0, copyLen)
                if (pixelStride == 1) {
                    System.arraycopy(row, 0, data, y * width, minOf(width, copyLen))
                } else {
                    val base = y * width
                    for (x in 0 until width) {
                        val index = x * pixelStride
                        if (index >= copyLen) break
                        data[base + x] = row[index]
                    }
                }
            }
            for (degrees in intArrayOf(0, 90, 270, 180)) {
                val (luminance, w, h) = rotate(data, width, height, degrees)
                val source = PlanarYUVLuminanceSource(luminance, w, h, 0, 0, w, h, false)
                val bitmap = BinaryBitmap(HybridBinarizer(source))
                val result = try {
                    reader.decodeWithState(bitmap)
                } catch (_: Throwable) {
                    null
                }
                if (result != null && result.text.isNotBlank()) {
                    deliver(result.text)
                    return
                }
            }
        } finally {
            decoding.set(false)
        }
    }

    private fun rotate(src: ByteArray, width: Int, height: Int, degrees: Int): Triple<ByteArray, Int, Int> {
        var current = src
        var w = width
        var h = height
        var remaining = degrees
        while (remaining >= 90) {
            current = rotateClockwise90(current, w, h)
            val tmp = w
            w = h
            h = tmp
            remaining -= 90
        }
        return Triple(current, w, h)
    }

    private fun rotateClockwise90(src: ByteArray, width: Int, height: Int): ByteArray {
        val dst = ByteArray(width * height)
        for (y in 0 until height) {
            val rowBase = y * width
            for (x in 0 until width) {
                val dstX = height - 1 - y
                val dstY = x
                dst[dstY * height + dstX] = src[rowBase + x]
            }
        }
        return dst
    }

    private fun deliver(text: String) {
        if (!done.compareAndSet(false, true)) return
        runOnUiThread {
            closeCamera()
            setResult(RESULT_OK, Intent().putExtra(EXTRA_QR, text))
            finish()
        }
    }

    private fun closeCamera() {
        val (session, device, reader, surface) = synchronized(cameraLock) {
            val current = listOf(captureSession, cameraDevice, imageReader, previewSurface)
            captureSession = null
            cameraDevice = null
            imageReader = null
            previewSurface = null
            current
        }
        runCatching { (session as? CameraCaptureSession)?.close() }
        runCatching { (device as? CameraDevice)?.close() }
        runCatching { (reader as? ImageReader)?.close() }
        runCatching { (surface as? Surface)?.release() }
    }

    override fun onResume() {
        super.onResume()
        active = true
        if (textureView.isAvailable && !done.get()) {
            openCamera(textureView.width, textureView.height)
        }
    }

    override fun onPause() {
        active = false
        closeCamera()
        super.onPause()
    }

    override fun onDestroy() {
        done.set(true)
        active = false
        closeCamera()
        backgroundThread?.quitSafely()
        backgroundThread = null
        backgroundHandler = null
        super.onDestroy()
    }

    companion object {
        const val EXTRA_QR = "qr"
    }
}
