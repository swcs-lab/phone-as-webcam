package id.web.studyworkchillsleep.phoneaswebcam

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.ImageFormat
import android.graphics.Matrix
import android.graphics.RectF
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.params.StreamConfigurationMap
import android.hardware.display.DisplayManager
import android.media.Image
import android.media.ImageReader
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.util.Size
import android.view.Display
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
import kotlin.math.hypot
import kotlin.math.roundToInt

/**
 * Minimal Camera2 + ZXing QR scanner for the desktop pairing offer.
 * Uses the camera permission already required by the sender; releases the
 * camera as soon as a QR code is decoded or the activity is left.
 */
class QrScannerActivity : Activity() {
    private data class PreviewGeometry(
        val previewSize: Size,
        val decodeSize: Size,
        val sensorOrientation: Int,
    )

    private lateinit var textureView: AspectTextureView
    private lateinit var hintView: TextView
    @Volatile private var geometry = PreviewGeometry(Size(1280, 720), Size(1280, 720), 90)
    private var cameraDevice: CameraDevice? = null
    private var captureSession: CameraCaptureSession? = null
    private var imageReader: ImageReader? = null
    private var previewSurface: Surface? = null
    private var backgroundThread: HandlerThread? = null
    private var backgroundHandler: Handler? = null
    private var displayListenerRegistered = false

    /**
     * TextureView measured to the camera preview's upright aspect ratio so the
     * surface is letterboxed/pillarboxed instead of stretched to full screen.
     */
    private class AspectTextureView(context: Context) : TextureView(context) {
        private var aspectWidth = 0
        private var aspectHeight = 0

        fun setAspectRatio(width: Int, height: Int) {
            if (width <= 0 || height <= 0) return
            if (width == aspectWidth && height == aspectHeight) return
            aspectWidth = width
            aspectHeight = height
            requestLayout()
        }

        override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
            val availableWidth = MeasureSpec.getSize(widthMeasureSpec)
            val availableHeight = MeasureSpec.getSize(heightMeasureSpec)
            if (aspectWidth <= 0 || aspectHeight <= 0) {
                setMeasuredDimension(availableWidth, availableHeight)
                return
            }
            val (width, height) = QrScannerGeometry.fitSize(
                availableWidth,
                availableHeight,
                aspectWidth,
                aspectHeight,
            )
            setMeasuredDimension(width, height)
        }
    }

    private val cameraLock = Any()
    @Volatile private var openGeneration = 0L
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
    @Volatile private var observedLogicalSize = 0 to 0

    private val displayListener = object : DisplayManager.DisplayListener {
        override fun onDisplayAdded(displayId: Int) {}
        override fun onDisplayRemoved(displayId: Int) {}
        override fun onDisplayChanged(displayId: Int) {
            if (displayId == Display.DEFAULT_DISPLAY) scheduleGeometryUpdate()
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val root = FrameLayout(this).apply {
            setBackgroundColor(Color.BLACK)
            layoutParams = ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            )
        }
        textureView = AspectTextureView(this).apply {
            layoutParams = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.CENTER,
            )
            addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> applyTransformIfSettled() }
            surfaceTextureListener = object : TextureView.SurfaceTextureListener {
                override fun onSurfaceTextureAvailable(surface: SurfaceTexture, width: Int, height: Int) {
                    if (active && !done.get()) openCamera()
                }

                override fun onSurfaceTextureSizeChanged(surface: SurfaceTexture, width: Int, height: Int) {
                    applyTransformIfSettled()
                }

                override fun onSurfaceTextureDestroyed(surface: SurfaceTexture): Boolean {
                    closeCamera()
                    return true
                }

                override fun onSurfaceTextureUpdated(surface: SurfaceTexture) {
                    val current = geometry
                    val matrix = FloatArray(16)
                    surface.getTransformMatrix(matrix)
                    val bufferWidth = current.previewSize.width.toDouble()
                    val bufferHeight = current.previewSize.height.toDouble()
                    val logicalWidth = hypot(matrix[0] * bufferWidth, matrix[1] * bufferHeight)
                        .roundToInt()
                    val logicalHeight = hypot(matrix[4] * bufferWidth, matrix[5] * bufferHeight)
                        .roundToInt()
                    if (logicalWidth <= 0 || logicalHeight <= 0) return
                    val size = logicalWidth to logicalHeight
                    if (size != observedLogicalSize) {
                        observedLogicalSize = size
                        applyTransformIfSettled()
                    }
                }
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

    private fun openCamera() {
        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) return
        closeCamera()
        val manager = getSystemService(CAMERA_SERVICE) as CameraManager
        try {
            val cameraId = chooseBackCamera(manager)
            val characteristics = manager.getCameraCharacteristics(cameraId)
            val map = characteristics.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
            val sensorOrientation =
                characteristics.get(CameraCharacteristics.SENSOR_ORIENTATION) ?: 90
            geometry = choosePreviewGeometry(map, sensorOrientation)
            observedLogicalSize = 0 to 0
            if (backgroundHandler == null) startBackgroundThread()
            scheduleGeometryUpdate()
            val generation = synchronized(cameraLock) {
                openGeneration += 1
                openGeneration
            }
            manager.openCamera(cameraId, cameraStateCallback(generation), backgroundHandler)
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

    private val preferredPreviewSizes = listOf(
        1280 to 720,
        960 to 720,
        1024 to 768,
        800 to 600,
        640 to 480,
    )

    private fun choosePreviewGeometry(map: StreamConfigurationMap?, sensorOrientation: Int): PreviewGeometry {
        val surfaceSizes = map?.getOutputSizes(SurfaceTexture::class.java)?.toList().orEmpty()
        val yuvSizes = map?.getOutputSizes(ImageFormat.YUV_420_888)?.toList().orEmpty()
        val common = if (surfaceSizes.isNotEmpty() && yuvSizes.isNotEmpty()) {
            surfaceSizes.filter { size ->
                yuvSizes.any { it.width == size.width && it.height == size.height }
            }
        } else {
            emptyList()
        }
        if (common.isNotEmpty()) {
            val chosen = pickSize(common) ?: common.first()
            return PreviewGeometry(chosen, chosen, sensorOrientation)
        }
        val preview = pickSize(surfaceSizes)
            ?: map?.getOutputSizes(ImageFormat.JPEG)?.firstOrNull()
            ?: Size(1280, 720)
        val decode = pickAspectMatchedSize(yuvSizes, preview) ?: preview
        return PreviewGeometry(preview, decode, sensorOrientation)
    }

    /**
     * Pick a preferred size, keeping the fallback within the concurrent
     * PRIV + YUV "preview" ceiling (at most 1920x1080) when ordinary sizes
     * are available.
     */
    private fun pickSize(sizes: List<Size>): Size? {
        if (sizes.isEmpty()) return null
        for ((w, h) in preferredPreviewSizes) {
            sizes.firstOrNull { it.width == w && it.height == h }?.let { return it }
        }
        val bounded = sizes.filter { it.width.toLong() * it.height <= MAX_PREVIEW_PIXELS }
        val candidates = bounded.ifEmpty { sizes }
        return candidates.minByOrNull { abs(it.width - 1280) + abs(it.height - 720) }
    }

    private fun pickAspectMatchedSize(sizes: List<Size>, preview: Size): Size? {
        if (sizes.isEmpty()) return null
        val sameAspect = sizes.filter {
            it.width.toLong() * preview.height == preview.width.toLong() * it.height
        }
        return pickSize(sameAspect.ifEmpty { sizes })
    }

    private fun displayRotation(): Int = try {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            display?.rotation ?: Surface.ROTATION_0
        } else {
            @Suppress("DEPRECATION")
            windowManager.defaultDisplay.rotation
        }
    } catch (_: Throwable) {
        Surface.ROTATION_0
    }

    private fun scheduleGeometryUpdate() {
        if (!::textureView.isInitialized) return
        textureView.post {
            if (done.get() || isFinishing || isDestroyed) return@post
            val (aspectWidth, aspectHeight) = currentAspect()
            // Called from posts/lifecycle callbacks, never synchronously from
            // layout or draw, so requestLayout() is safe here.
            textureView.setAspectRatio(aspectWidth, aspectHeight)
            applyTransformIfSettled()
        }
    }

    private fun currentAspect(): Pair<Int, Int> {
        val current = geometry
        return QrScannerGeometry.previewAspect(
            current.previewSize.width,
            current.previewSize.height,
            current.sensorOrientation,
            displayRotation(),
        )
    }

    private fun applyTransformIfSettled() {
        if (!::textureView.isInitialized) return
        val viewWidth = textureView.width
        val viewHeight = textureView.height
        if (viewWidth <= 0 || viewHeight <= 0) return
        val rotation = displayRotation()
        val current = geometry
        val (aspectWidth, aspectHeight) = currentAspect()
        // Wait for the aspect-fit layout pass before applying the matrix.
        val difference = abs(viewWidth.toLong() * aspectHeight - viewHeight.toLong() * aspectWidth)
        if (difference > maxOf(aspectWidth, aspectHeight).toLong()) return
        val matrix = Matrix()
        val observed = observedLogicalSize
        val tolerance = maxOf(aspectWidth, aspectHeight).toLong()
        val observedWidth = observed.first.toLong()
        val observedHeight = observed.second.toLong()
        // SurfaceTexture's transform (which includes the camera sensor
        // orientation and, on many devices, the TextureView display-rotation
        // hint) already presents logical dimensions in the target orientation.
        // Only compensate with an extra rotation when the observed logical
        // frame is still rotated 90 degrees relative to the upright target.
        val swapped = observedWidth > 0 && observedHeight > 0 &&
            abs(observedWidth * aspectWidth - observedHeight * aspectHeight) <= tolerance
        if (swapped) {
            val logicalWidth = observedWidth.toFloat()
            val logicalHeight = observedHeight.toFloat()
            val viewRect = RectF(0f, 0f, viewWidth.toFloat(), viewHeight.toFloat())
            val centerX = viewRect.centerX()
            val centerY = viewRect.centerY()
            val bufferRect = RectF(0f, 0f, logicalWidth, logicalHeight)
            bufferRect.offset(centerX - bufferRect.centerX(), centerY - bufferRect.centerY())
            matrix.setRectToRect(viewRect, bufferRect, Matrix.ScaleToFit.FILL)
            val scale = maxOf(
                viewWidth.toFloat() / logicalHeight,
                viewHeight.toFloat() / logicalWidth,
            )
            matrix.postScale(scale, scale, centerX, centerY)
            matrix.postRotate((90 * (rotation - 2)).toFloat(), centerX, centerY)
        }
        textureView.setTransform(matrix)
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        scheduleGeometryUpdate()
    }

    private fun cameraStateCallback(generation: Long) = object : CameraDevice.StateCallback() {
        override fun onOpened(camera: CameraDevice) {
            val keep = synchronized(cameraLock) {
                if (generation != openGeneration || !active || done.get() || isFinishing || isDestroyed) {
                    false
                } else {
                    val previous = cameraDevice
                    cameraDevice = camera
                    if (previous != null && previous !== camera) {
                        runCatching { previous.close() }
                    }
                    true
                }
            }
            if (!keep) {
                runCatching { camera.close() }
                return
            }
            runOnUiThread { if (!done.get()) createSession(generation) }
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
                if (::hintView.isInitialized) {
                    hintView.text = if (error == ERROR_CAMERA_IN_USE || error == ERROR_MAX_CAMERAS_IN_USE) {
                        "Camera is busy — stop sending or disconnect, then scan again."
                    } else {
                        "Camera error ($error)"
                    }
                }
            }
        }
    }

    private fun createSession(generation: Long) {
        val current = geometry
        val camera = synchronized(cameraLock) {
            if (generation != openGeneration || done.get() || !active) null else cameraDevice
        } ?: return
        val handler = backgroundHandler ?: return
        try {
            val texture = textureView.surfaceTexture ?: return
            texture.setDefaultBufferSize(current.previewSize.width, current.previewSize.height)
            val surface = Surface(texture)
            val reader = ImageReader.newInstance(
                current.decodeSize.width,
                current.decodeSize.height,
                ImageFormat.YUV_420_888,
                2,
            )
            val assigned = synchronized(cameraLock) {
                if (generation != openGeneration || done.get() || !active || cameraDevice !== camera) {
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
            reader.setOnImageAvailableListener({ imageReader -> handleImageAvailable(imageReader) }, handler)
            val targets = listOf(surface, reader.surface)
            @Suppress("DEPRECATION")
            camera.createCaptureSession(targets, object : CameraCaptureSession.StateCallback() {
                override fun onConfigured(session: CameraCaptureSession) {
                    val device = synchronized(cameraLock) {
                        if (generation != openGeneration || done.get() || !active || cameraDevice !== camera) {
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
                        runOnUiThread {
                            if (!done.get() && generation == openGeneration) {
                                closeCamera()
                                hintView.text = "Could not start camera preview."
                            }
                        }
                    }
                }

                override fun onConfigureFailed(session: CameraCaptureSession) {
                    runCatching { session.close() }
                    runOnUiThread {
                        if (!done.get() && generation == openGeneration) {
                            closeCamera()
                            hintView.text = "Camera preview configuration failed."
                        }
                    }
                }
            }, handler)
        } catch (_: Throwable) {
            if (!done.get() && generation == openGeneration) {
                closeCamera()
                hintView.text = "Could not start camera scanning."
            }
        }
    }

    private fun handleImageAvailable(imageReader: ImageReader) {
        val image = try {
            imageReader.acquireLatestImage()
        } catch (_: Throwable) {
            null
        }
        if (image != null) {
            try {
                decodeImage(image)
            } catch (_: Throwable) {
                // Reader/image can be closed while decoding during pause/finish.
            } finally {
                runCatching { image.close() }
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
        synchronized(cameraLock) {
            openGeneration += 1
        }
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
        runCatching { (reader as? ImageReader)?.setOnImageAvailableListener(null, null) }
        runCatching { (reader as? ImageReader)?.close() }
        runCatching { (surface as? Surface)?.release() }
    }

    override fun onResume() {
        super.onResume()
        active = true
        if (!displayListenerRegistered) {
            try {
                val manager = getSystemService(DISPLAY_SERVICE) as DisplayManager
                manager.registerDisplayListener(displayListener, null)
                displayListenerRegistered = true
            } catch (_: Throwable) {
                displayListenerRegistered = false
            }
        }
        if (textureView.isAvailable && !done.get()) {
            openCamera()
        }
    }

    override fun onPause() {
        active = false
        if (displayListenerRegistered) {
            try {
                val manager = getSystemService(DISPLAY_SERVICE) as DisplayManager
                manager.unregisterDisplayListener(displayListener)
            } catch (_: Throwable) {
                // ignore unregister failures
            }
            displayListenerRegistered = false
        }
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
        private const val MAX_PREVIEW_PIXELS = 1920L * 1080L
    }
}
