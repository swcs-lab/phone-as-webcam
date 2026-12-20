package id.web.studyworkchillsleep.phoneaswebcam

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Rect
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.params.MeteringRectangle
import android.hardware.display.DisplayManager
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.opengl.EGL14
import android.opengl.EGLExt
import android.opengl.EGLConfig
import android.opengl.EGLContext
import android.opengl.EGLDisplay
import android.opengl.EGLSurface
import android.opengl.GLES11Ext
import android.opengl.GLES20
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import android.view.Display
import android.view.Surface
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.FloatBuffer
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.math.ceil
import kotlin.math.hypot
import kotlin.math.roundToInt

/** Camera2 -> EGL (SurfaceTexture to encoder input surface) -> MediaCodec
 * (H.264/HEVC) -> Annex B 0x08 frames. */
class VideoPipeline(
    private val context: Context,
    val cameraId: String,
    private val codecId: Int,
    val width: Int,
    val height: Int,
    val fps: Int,
    private val onConfig: (ByteArray) -> Unit,
    private val onFrame: (Float, ByteArray, Session) -> Unit,
    private val sessionRef: () -> Session?,
    private val onError: (String) -> Unit
) {
    private val cameraManager = context.getSystemService(Context.CAMERA_SERVICE) as CameraManager
    private val characteristics = cameraManager.getCameraCharacteristics(cameraId)
    private val activeArray: Rect =
        characteristics.get(CameraCharacteristics.SENSOR_INFO_ACTIVE_ARRAY_SIZE) ?: Rect(0, 0, width, height)
    // Camera2 maps SCALER_CROP_REGION directly onto the output buffer. The
    // sensor active array is usually 4:3 while the stream is often 16:9 (or
    // 16:9 sensor vs 4:3 stream); using the whole active array would stretch
    // the image. Crop a centered region with the stream's aspect ratio first,
    // then apply zoom inside it.
    private val baseCrop: Rect = centeredCrop(activeArray, width, height)
    private val maxDigitalZoom: Float =
        characteristics.get(CameraCharacteristics.SCALER_AVAILABLE_MAX_DIGITAL_ZOOM) ?: 1f
    private val maxFocusDistance: Float =
        characteristics.get(CameraCharacteristics.LENS_INFO_MINIMUM_FOCUS_DISTANCE) ?: 0f
    private val support = characteristics.get(CameraCharacteristics.CONTROL_AF_AVAILABLE_MODES) ?: IntArray(0)
    private val hasFlash: Boolean = characteristics.get(CameraCharacteristics.FLASH_INFO_AVAILABLE) ?: false
    private val display: Display? = try {
        (context.getSystemService(Context.DISPLAY_SERVICE) as? DisplayManager)?.getDisplay(Display.DEFAULT_DISPLAY)
    } catch (_: Throwable) {
        null
    }
    @Volatile private var tapRegions: Array<MeteringRectangle>? = null

    @Volatile private var running = false
    @Volatile private var mirror = false
    @Volatile private var aeAwbLock = false
    @Volatile private var torchOn = false
    @Volatile private var zoomPercent = 0
    @Volatile private var manualFocusDiopters = -1f
    // Stable physical rotation from sensors (0/90/180/270), or null to fall
    // back to the display rotation exactly as before.
    @Volatile private var sensorOrientationDegrees: Int? = null

    private var cameraThread: HandlerThread? = null
    private var cameraHandler: Handler? = null
    private var renderThread: HandlerThread? = null
    private var renderHandler: Handler? = null
    private var outputThread: Thread? = null
    private var cameraDevice: CameraDevice? = null
    private var captureSession: CameraCaptureSession? = null
    private var encoder: MediaCodec? = null
    private var encoderInputSurface: Surface? = null
    private var pendingConfig: ByteArray? = null
    private var basePtsUs = -1L
    private var lastSentPts = 0f

    // EGL / GL state, owned by renderHandler thread.
    private var eglDisplay: EGLDisplay = EGL14.EGL_NO_DISPLAY
    private var eglContext: EGLContext = EGL14.EGL_NO_CONTEXT
    private var eglSurface: EGLSurface = EGL14.EGL_NO_SURFACE
    private var program = 0
    private var posLoc = 0
    private var texMatrixLoc = 0
    private var mirrorLoc = 0
    private var textureId = 0
    private var vertexBuffer: FloatBuffer? = null
    private var surfaceTexture: SurfaceTexture? = null
    private var cameraSurface: Surface? = null
    private val stMatrix = FloatArray(16)
    // Combined screen-NDC -> buffer-sample matrix uploaded to the shader
    // (SurfaceTexture transform * rotation/cover-scale geometry).
    private val uvMatrix = FloatArray(16)
    // Snapshot for tap-to-focus: s = [0]*x + [1]*y + [2], t = [3]*x + [4]*y + [5].
    private val tapLock = Any()
    private val tapMap = floatArrayOf(0f, 0f, 0.5f, 0f, 0f, 0.5f)

    fun start() {
        if (running) return
        val mime = if (codecId == 2) MediaFormat.MIMETYPE_VIDEO_HEVC else MediaFormat.MIMETYPE_VIDEO_AVC
        val format = MediaFormat.createVideoFormat(mime, width, height).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
            setInteger(MediaFormat.KEY_BIT_RATE, maxOf(width * height * 4, 2_000_000))
            setInteger(MediaFormat.KEY_FRAME_RATE, fps)
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 2)
            if (Build.VERSION.SDK_INT >= 29) setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0)
        }
        val codec = MediaCodec.createEncoderByType(mime)
        codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
        val inputSurface = codec.createInputSurface()
        encoder = codec
        encoderInputSurface = inputSurface
        codec.start()
        pendingConfig = null
        basePtsUs = -1L
        lastSentPts = 0f
        running = true

        val output = Thread({ encoderLoop(codec) }, "pw-video-out")
        output.isDaemon = true
        outputThread = output
        output.start()

        try {
            setupRenderThread(inputSurface)
            setupCameraThread()
        } catch (t: Throwable) {
            stop()
            throw t
        }
    }

    @SuppressLint("MissingPermission")
    private fun setupCameraThread() {
        val thread = HandlerThread("pw-camera").also { it.start() }
        val handler = Handler(thread.looper)
        cameraThread = thread
        cameraHandler = handler
        val ready = CountDownLatch(1)
        var error: String? = null
        handler.post {
            try {
                cameraManager.openCamera(cameraId, object : CameraDevice.StateCallback() {
                    override fun onOpened(camera: CameraDevice) {
                        cameraDevice = camera
                        try {
                            val surf = cameraSurface ?: throw IllegalStateException("camera surface missing")
                            camera.createCaptureSession(listOf(surf), object : CameraCaptureSession.StateCallback() {
                                override fun onConfigured(session: CameraCaptureSession) {
                                    captureSession = session
                                    try {
                                        applyRepeatingRequest()
                                    } catch (t: Throwable) {
                                        error = "apply request failed: ${t.message}"
                                    }
                                    ready.countDown()
                                }
                                override fun onConfigureFailed(session: CameraCaptureSession) {
                                    error = "capture session configure failed"
                                    ready.countDown()
                                }
                            }, handler)
                        } catch (t: Throwable) {
                            error = t.message ?: t.toString()
                            ready.countDown()
                        }
                    }
                    override fun onDisconnected(camera: CameraDevice) { camera.close() }
                    override fun onError(camera: CameraDevice, err: Int) {
                        camera.close()
                        if (error == null) error = "camera error $err"
                        ready.countDown()
                    }
                }, handler)
            } catch (t: Throwable) {
                error = t.message ?: t.toString()
                ready.countDown()
            }
        }
        if (!ready.await(4, TimeUnit.SECONDS) || error != null) {
            throw IllegalStateException(error ?: "camera open timed out")
        }
    }

    private fun setupRenderThread(inputSurface: Surface) {
        val thread = HandlerThread("pw-egl").also { it.start() }
        val handler = Handler(thread.looper)
        renderThread = thread
        renderHandler = handler
        val ready = CountDownLatch(1)
        var error: String? = null
        handler.post {
            try {
                eglDisplay = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY)
                if (eglDisplay == EGL14.EGL_NO_DISPLAY) throw IllegalStateException("no EGL display")
                val version = IntArray(2)
                if (!EGL14.eglInitialize(eglDisplay, version, 0, version, 1)) throw IllegalStateException("eglInitialize failed")
                val configAttrs = intArrayOf(
                    EGL14.EGL_RED_SIZE, 8,
                    EGL14.EGL_GREEN_SIZE, 8,
                    EGL14.EGL_BLUE_SIZE, 8,
                    EGL14.EGL_ALPHA_SIZE, 8,
                    EGL14.EGL_RENDERABLE_TYPE, EGL14.EGL_OPENGL_ES2_BIT,
                    EGL_RECORDABLE_ANDROID, 1,
                    EGL14.EGL_NONE
                )
                val configs = arrayOfNulls<EGLConfig>(1)
                val numConfigs = IntArray(1)
                if (!EGL14.eglChooseConfig(eglDisplay, configAttrs, 0, configs, 0, 1, numConfigs, 0) || numConfigs[0] <= 0) {
                    throw IllegalStateException("eglChooseConfig failed")
                }
                eglContext = EGL14.eglCreateContext(
                    eglDisplay, configs[0], EGL14.EGL_NO_CONTEXT,
                    intArrayOf(EGL14.EGL_CONTEXT_CLIENT_VERSION, 2, EGL14.EGL_NONE), 0
                )
                if (eglContext == EGL14.EGL_NO_CONTEXT) throw IllegalStateException("eglCreateContext failed")
                eglSurface = EGL14.eglCreateWindowSurface(eglDisplay, configs[0], inputSurface, intArrayOf(EGL14.EGL_NONE), 0)
                if (eglSurface == EGL14.EGL_NO_SURFACE) throw IllegalStateException("eglCreateWindowSurface failed")
                if (!EGL14.eglMakeCurrent(eglDisplay, eglSurface, eglSurface, eglContext)) {
                    throw IllegalStateException("eglMakeCurrent failed")
                }
                setupGl()
                val st = SurfaceTexture(textureId)
                st.setDefaultBufferSize(width, height)
                st.setOnFrameAvailableListener({ onCameraFrame() }, handler)
                surfaceTexture = st
                cameraSurface = Surface(st)
            } catch (t: Throwable) {
                error = t.message ?: t.toString()
            } finally {
                ready.countDown()
            }
        }
        if (!ready.await(4, TimeUnit.SECONDS) || error != null) {
            throw IllegalStateException(error ?: "EGL setup timed out")
        }
    }

    private fun compileShader(type: Int, source: String): Int {
        val shader = GLES20.glCreateShader(type)
        GLES20.glShaderSource(shader, source)
        GLES20.glCompileShader(shader)
        val status = IntArray(1)
        GLES20.glGetShaderiv(shader, GLES20.GL_COMPILE_STATUS, status, 0)
        if (status[0] == 0) {
            val log = GLES20.glGetShaderInfoLog(shader)
            GLES20.glDeleteShader(shader)
            throw IllegalStateException("shader compile failed: $log")
        }
        return shader
    }

    private fun displayRotationDegrees(): Int {
        return try {
            when (display?.rotation ?: Surface.ROTATION_0) {
                Surface.ROTATION_90 -> 90
                Surface.ROTATION_180 -> 180
                Surface.ROTATION_270 -> 270
                else -> 0
            }
        } catch (_: Throwable) {
            0
        }
    }

    /** Live sensor orientation override; null restores display-rotation fallback. */
    fun setSensorOrientationDegrees(degrees: Int?) {
        sensorOrientationDegrees = degrees?.let { OrientationMath.normalizeQuadrant(it) }
    }

    /** Effective display-domain rotation: sensor if stable, else display fallback. */
    fun currentRotationDegrees(): Int = sensorOrientationDegrees ?: displayRotationDegrees()

    fun isUsingSensorOrientation(): Boolean = sensorOrientationDegrees != null

    /**
     * Build screen-NDC -> buffer-sample matrix from the SurfaceTexture
     * transform matrix and the current display rotation.
     *
     * The SurfaceTexture matrix rotates/mirrors the sensor buffer into the
     * device's natural orientation (portrait on this phone), so on its own it
     * turns a landscape stream into a portrait logical image. Mapping that
     * square UV domain onto a 16:9 viewport without adjusting geometry swaps
     * the axes and stretches the picture by (16/9)^2. Here we rotate the
     * logical image by the remaining device rotation and scale uniformly to
     * cover the output frame with square pixels.
     */
    private fun updateUvMatrix() {
        val m = stMatrix
        val bufW = width.toDouble()
        val bufH = height.toDouble()
        // Logical (SurfaceTexture) image size in pixels for the unit UV square.
        val lw = hypot(m[0] * bufW, m[1] * bufH)
        val lh = hypot(m[4] * bufW, m[5] * bufH)
        val outW = width.toDouble()
        val outH = height.toDouble()
        if (!lw.isFinite() || !lh.isFinite() || lw <= 1e-6 || lh <= 1e-6) {
            // Degenerate transform: map NDC [-1,1] onto UV [0,1] and center taps.
            uvMatrix.fill(0f)
            uvMatrix[0] = 0.5f
            uvMatrix[5] = 0.5f
            uvMatrix[10] = 1f
            uvMatrix[12] = 0.5f
            uvMatrix[13] = 0.5f
            uvMatrix[15] = 1f
            synchronized(tapLock) {
                tapMap[0] = 0.5f
                tapMap[1] = 0f
                tapMap[2] = 0.5f
                tapMap[3] = 0f
                tapMap[4] = 0.5f
                tapMap[5] = 0.5f
            }
            return
        }
        val extraRotation = OrientationMath.extraGlRotationDegrees(currentRotationDegrees())
        // G maps screen NDC (x right, y up) to logical-image UV (u right, v up).
        var ga = 0.0
        var gb = 0.0
        var gc = 0.0
        var gd = 0.0
        when (extraRotation) {
            90 -> {
                // Rotate logical image 90 deg clockwise; upright size = lh x lw.
                val k = maxOf(outW / lh, outH / lw)
                gb = -outH / (2.0 * k * lw)
                gc = outW / (2.0 * k * lh)
            }
            180 -> {
                val k = maxOf(outW / lw, outH / lh)
                ga = -outW / (2.0 * k * lw)
                gd = -outH / (2.0 * k * lh)
            }
            270 -> {
                // Rotate logical image 270 deg clockwise (90 deg CCW).
                val k = maxOf(outW / lh, outH / lw)
                gb = outH / (2.0 * k * lw)
                gc = -outW / (2.0 * k * lh)
            }
            else -> {
                val k = maxOf(outW / lw, outH / lh)
                ga = outW / (2.0 * k * lw)
                gd = outH / (2.0 * k * lh)
            }
        }
        // T = M * G: screen NDC -> (s, t) in the camera buffer.
        val t0 = m[0] * ga + m[4] * gc
        val t1 = m[1] * ga + m[5] * gc
        val t4 = m[0] * gb + m[4] * gd
        val t5 = m[1] * gb + m[5] * gd
        val t12 = m[0] * 0.5 + m[4] * 0.5 + m[12]
        val t13 = m[1] * 0.5 + m[5] * 0.5 + m[13]
        uvMatrix.fill(0f)
        uvMatrix[0] = t0.toFloat()
        uvMatrix[1] = t1.toFloat()
        uvMatrix[4] = t4.toFloat()
        uvMatrix[5] = t5.toFloat()
        uvMatrix[10] = 1f
        uvMatrix[12] = t12.toFloat()
        uvMatrix[13] = t13.toFloat()
        uvMatrix[15] = 1f
        synchronized(tapLock) {
            tapMap[0] = t0.toFloat()
            tapMap[1] = t4.toFloat()
            tapMap[2] = t12.toFloat()
            tapMap[3] = t1.toFloat()
            tapMap[4] = t5.toFloat()
            tapMap[5] = t13.toFloat()
        }
    }

    private fun setupGl() {
        val vertexSrc = """
            attribute vec4 aPos;
            uniform mat4 uTexMatrix;
            uniform float uMirror;
            varying vec2 vTex;
            void main() {
                gl_Position = vec4(aPos.x * uMirror, aPos.y, 0.0, 1.0);
                vTex = (uTexMatrix * vec4(aPos.x, aPos.y, 0.0, 1.0)).xy;
            }
        """.trimIndent()
        val fragmentSrc = """
            #extension GL_OES_EGL_image_external : require
            precision mediump float;
            varying vec2 vTex;
            uniform samplerExternalOES sTex;
            void main() {
                gl_FragColor = texture2D(sTex, vTex);
            }
        """.trimIndent()
        val vs = compileShader(GLES20.GL_VERTEX_SHADER, vertexSrc)
        val fs = compileShader(GLES20.GL_FRAGMENT_SHADER, fragmentSrc)
        program = GLES20.glCreateProgram()
        GLES20.glAttachShader(program, vs)
        GLES20.glAttachShader(program, fs)
        GLES20.glLinkProgram(program)
        val linked = IntArray(1)
        GLES20.glGetProgramiv(program, GLES20.GL_LINK_STATUS, linked, 0)
        if (linked[0] == 0) throw IllegalStateException("program link failed: ${GLES20.glGetProgramInfoLog(program)}")
        GLES20.glDeleteShader(vs)
        GLES20.glDeleteShader(fs)
        posLoc = GLES20.glGetAttribLocation(program, "aPos")
        texMatrixLoc = GLES20.glGetUniformLocation(program, "uTexMatrix")
        mirrorLoc = GLES20.glGetUniformLocation(program, "uMirror")
        GLES20.glUseProgram(program)
        GLES20.glUniform1i(GLES20.glGetUniformLocation(program, "sTex"), 0)

        val vertices = floatArrayOf(
            -1f, -1f,
            1f, -1f,
            -1f, 1f,
            1f, 1f
        )
        vertexBuffer = ByteBuffer.allocateDirect(vertices.size * 4).order(ByteOrder.nativeOrder()).asFloatBuffer().apply {
            put(vertices)
            position(0)
        }
        val tex = IntArray(1)
        GLES20.glGenTextures(1, tex, 0)
        textureId = tex[0]
        GLES20.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, textureId)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_MIN_FILTER, GLES20.GL_LINEAR)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_MAG_FILTER, GLES20.GL_LINEAR)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_WRAP_S, GLES20.GL_CLAMP_TO_EDGE)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_WRAP_T, GLES20.GL_CLAMP_TO_EDGE)
    }

    private fun onCameraFrame() {
        if (!running) return
        val st = surfaceTexture ?: return
        try {
            st.updateTexImage()
            st.getTransformMatrix(stMatrix)
            updateUvMatrix()
            EGLExt.eglPresentationTimeANDROID(eglDisplay, eglSurface, System.nanoTime())
            GLES20.glViewport(0, 0, width, height)
            GLES20.glClearColor(0f, 0f, 0f, 1f)
            GLES20.glClear(GLES20.GL_COLOR_BUFFER_BIT)
            GLES20.glUseProgram(program)
            GLES20.glActiveTexture(GLES20.GL_TEXTURE0)
            GLES20.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, textureId)
            GLES20.glUniformMatrix4fv(texMatrixLoc, 1, false, uvMatrix, 0)
            GLES20.glUniform1f(mirrorLoc, if (mirror) -1f else 1f)
            val vb = vertexBuffer ?: return
            vb.position(0)
            GLES20.glEnableVertexAttribArray(posLoc)
            GLES20.glVertexAttribPointer(posLoc, 2, GLES20.GL_FLOAT, false, 8, vb)
            GLES20.glDrawArrays(GLES20.GL_TRIANGLE_STRIP, 0, 4)
            GLES20.glDisableVertexAttribArray(posLoc)
            EGL14.eglSwapBuffers(eglDisplay, eglSurface)
        } catch (t: Throwable) {
            if (running) onError("render error: ${t.message}")
        }
    }

    private fun encoderLoop(codec: MediaCodec) {
        val info = MediaCodec.BufferInfo()
        try {
            while (running) {
                val index = try {
                    codec.dequeueOutputBuffer(info, 10_000)
                } catch (_: IllegalStateException) {
                    break
                }
                when {
                    index == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED -> {
                        val cfg = readConfig(codec)
                        if (cfg.isNotEmpty()) pendingConfig = cfg
                    }
                    index >= 0 -> {
                        val buf = codec.getOutputBuffer(index)
                        var data: ByteArray? = null
                        if (buf != null && info.size > 0) {
                            val copy = ByteArray(info.size)
                            buf.position(info.offset)
                            buf.get(copy, 0, info.size)
                            data = copy
                        }
                        codec.releaseOutputBuffer(index, false)
                        if (data == null) continue
                        if ((info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0) {
                            pendingConfig = data
                            continue
                        }
                        val annexB = ensureAnnexB(data)
                        if (annexB.size > 0x4c4b38) continue
                        val isKey = (info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME) != 0
                        if (isKey) {
                            pendingConfig?.let { cfg ->
                                pendingConfig = null
                                onConfig(cfg)
                            }
                        }
                        var ptsUs = info.presentationTimeUs
                        if (basePtsUs < 0L) basePtsUs = ptsUs
                        var pts = (ptsUs - basePtsUs) / 1_000_000f
                        if (pts < 0f) pts = 0f
                        val session = sessionRef()
                        if (session != null) {
                            session.pace(lastSentPts, pts)
                            lastSentPts = pts
                            onFrame(pts, annexB, session)
                        }
                    }
                }
            }
        } catch (t: Throwable) {
            if (running) onError("encoder output error: ${t.message}")
        }
    }

    private fun readConfig(codec: MediaCodec): ByteArray {
        val fmt = codec.outputFormat
        val out = ByteArrayOutputStream()
        for (key in arrayOf("csd-0", "csd-1", "csd-2")) {
            val bb = fmt.getByteBuffer(key) ?: continue
            val arr = ByteArray(bb.remaining())
            bb.get(arr)
            if (arr.isEmpty()) continue
            if (!hasStartCode(arr)) out.write(byteArrayOf(0, 0, 0, 1))
            out.write(arr)
        }
        return out.toByteArray()
    }

    private fun hasStartCode(data: ByteArray): Boolean {
        if (data.size >= 4 && data[0].toInt() == 0 && data[1].toInt() == 0 && data[2].toInt() == 0 && data[3].toInt() == 1) return true
        if (data.size >= 3 && data[0].toInt() == 0 && data[1].toInt() == 0 && data[2].toInt() == 1) return true
        return false
    }

    private fun ensureAnnexB(data: ByteArray): ByteArray =
        if (hasStartCode(data)) data else byteArrayOf(0, 0, 0, 1) + data

    private fun centeredCrop(active: Rect, outWidth: Int, outHeight: Int): Rect {
        if (active.width() <= 0 || active.height() <= 0 || outWidth <= 0 || outHeight <= 0) return active
        val outAspect = outWidth.toDouble() / outHeight.toDouble()
        val activeAspect = active.width().toDouble() / active.height().toDouble()
        return if (activeAspect > outAspect) {
            // Sensor is wider than the stream: crop left/right.
            val cropW = (active.height() * outAspect).roundToInt().coerceIn(1, active.width())
            val left = active.left + (active.width() - cropW) / 2
            Rect(left, active.top, left + cropW, active.bottom)
        } else {
            // Sensor is taller than the stream: crop top/bottom.
            val cropH = (active.width() / outAspect).roundToInt().coerceIn(1, active.height())
            val top = active.top + (active.height() - cropH) / 2
            Rect(active.left, top, active.right, top + cropH)
        }
    }

    /** Visible sensor region for the current zoom, always inside [baseCrop]. */
    private fun currentCropRegion(): Rect {
        val zoom = zoomPercent.coerceIn(0, 100)
        val maxZoom = if (maxDigitalZoom.isFinite() && maxDigitalZoom > 1f) maxDigitalZoom else 1f
        if (zoom <= 0 || maxZoom <= 1f) return baseCrop
        // Camera2 forbids crop dimensions below activeArray / maxDigitalZoom.
        val minW = ceil(activeArray.width() / maxZoom.toDouble()).toInt().coerceAtLeast(1)
        val minH = ceil(activeArray.height() / maxZoom.toDouble()).toInt().coerceAtLeast(1)
        if (baseCrop.width() < minW || baseCrop.height() < minH) return baseCrop
        // The stream-aspect crop is smaller than the active array on one axis,
        // so cap zoom at the largest factor that still respects that minimum.
        val effectiveMax = minOf(
            maxZoom.toDouble(),
            baseCrop.width().toDouble() / minW.toDouble(),
            baseCrop.height().toDouble() / minH.toDouble()
        ).toFloat()
        if (effectiveMax <= 1f) return baseCrop
        val factor = 1f + (effectiveMax - 1f) * (zoom / 100f)
        val w = ceil(baseCrop.width() / factor.toDouble()).toInt().coerceIn(minW, baseCrop.width())
        val h = ceil(baseCrop.height() / factor.toDouble()).toInt().coerceIn(minH, baseCrop.height())
        val left = baseCrop.centerX() - w / 2
        val top = baseCrop.centerY() - h / 2
        val right = (left + w).coerceAtMost(baseCrop.right)
        val bottom = (top + h).coerceAtMost(baseCrop.bottom)
        return Rect(left.coerceAtLeast(baseCrop.left), top.coerceAtLeast(baseCrop.top), right, bottom)
    }

    private fun buildRepeatingRequest(): CaptureRequest? {
        val cam = cameraDevice ?: return null
        val surf = cameraSurface ?: return null
        val builder = cam.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW)
        builder.addTarget(surf)
        builder.set(CaptureRequest.CONTROL_MODE, android.hardware.camera2.CameraMetadata.CONTROL_MODE_AUTO)
        builder.set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON)
        val regions = tapRegions
        if (manualFocusDiopters >= 0f && maxFocusDistance > 0f) {
            builder.set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_OFF)
            builder.set(CaptureRequest.LENS_FOCUS_DISTANCE, manualFocusDiopters.coerceIn(0f, maxFocusDistance))
        } else if (regions != null && aeAwbLock && hasAf()) {
            builder.set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_AUTO)
            builder.set(CaptureRequest.CONTROL_AF_REGIONS, regions)
            builder.set(CaptureRequest.CONTROL_AE_REGIONS, regions)
        } else {
            builder.set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_VIDEO)
        }
        builder.set(CaptureRequest.CONTROL_AE_LOCK, aeAwbLock)
        builder.set(CaptureRequest.CONTROL_AWB_LOCK, aeAwbLock)
        builder.set(CaptureRequest.FLASH_MODE, if (torchOn && hasFlash) CaptureRequest.FLASH_MODE_TORCH else CaptureRequest.FLASH_MODE_OFF)
        builder.set(CaptureRequest.CONTROL_VIDEO_STABILIZATION_MODE, CaptureRequest.CONTROL_VIDEO_STABILIZATION_MODE_OFF)
        builder.set(CaptureRequest.SCALER_CROP_REGION, currentCropRegion())
        return builder.build()
    }

    private fun applyRepeatingRequest() {
        val session = captureSession ?: return
        val handler = cameraHandler ?: return
        val request = buildRepeatingRequest() ?: return
        session.setRepeatingRequest(request, null, handler)
    }

    private fun postControl(block: () -> Unit) {
        val handler = cameraHandler ?: return
        handler.post {
            try {
                block()
                applyRepeatingRequest()
            } catch (t: Throwable) {
                Log.w(TAG, "control error: ${t.message}")
            }
        }
    }

    fun setZoom(percent: Int) {
        zoomPercent = percent.coerceIn(0, 100)
        postControl {}
    }

    fun setAeAwbLock(lock: Boolean) {
        aeAwbLock = lock
        postControl {}
    }

    fun toggleMirror(): Boolean {
        mirror = !mirror
        return mirror
    }

    fun toggleTorch(): Boolean {
        if (!hasFlash) {
            torchOn = false
            return false
        }
        torchOn = !torchOn
        postControl {}
        return torchOn
    }

    fun isTorchOn(): Boolean = torchOn
    fun isMirrorOn(): Boolean = mirror
    fun currentZoom(): Int = zoomPercent
    fun hasAf(): Boolean = support.any { it == CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_VIDEO || it == CaptureRequest.CONTROL_AF_MODE_AUTO }
    fun maxZoomPercent(): Int = 100

    fun focusPoint(x: Float, y: Float, unlockContinuous: Boolean) {
        val handler = cameraHandler ?: return
        handler.post {
            try {
                if (unlockContinuous) {
                    aeAwbLock = false
                    tapRegions = null
                    manualFocusDiopters = -1f
                    applyRepeatingRequest()
                    return@post
                }
                val session = captureSession ?: return@post
                val cam = cameraDevice ?: return@post
                val surf = cameraSurface ?: return@post
                val crop = currentCropRegion()
                // Map displayed output (left-top origin) through the same
                // rotation/cover/mirror transform used for rendering, then
                // from buffer UV (s,t) into the sensor crop region.
                val contentX = (2f * x.coerceIn(0f, 1f) - 1f) * (if (mirror) -1f else 1f)
                val contentY = 1f - 2f * y.coerceIn(0f, 1f)
                val s: Float
                val t: Float
                synchronized(tapLock) {
                    s = (tapMap[0] * contentX + tapMap[1] * contentY + tapMap[2]).coerceIn(0f, 1f)
                    t = (tapMap[3] * contentX + tapMap[4] * contentY + tapMap[5]).coerceIn(0f, 1f)
                }
                val cx = crop.left + (s * crop.width()).roundToInt().coerceIn(0, crop.width() - 1)
                val cy = crop.top + (t * crop.height()).roundToInt().coerceIn(0, crop.height() - 1)
                val half = minOf(crop.width(), crop.height()) / 10
                val rect = Rect(
                    (cx - half).coerceIn(crop.left, crop.right - 1),
                    (cy - half).coerceIn(crop.top, crop.bottom - 1),
                    (cx + half).coerceIn(crop.left + 1, crop.right),
                    (cy + half).coerceIn(crop.top + 1, crop.bottom)
                )
                val builder = cam.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW)
                builder.addTarget(surf)
                val region = MeteringRectangle(rect, MeteringRectangle.METERING_WEIGHT_MAX)
                val regions = arrayOf(region)
                builder.set(CaptureRequest.CONTROL_MODE, android.hardware.camera2.CameraMetadata.CONTROL_MODE_AUTO)
                builder.set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON)
                builder.set(CaptureRequest.CONTROL_AF_REGIONS, regions)
                builder.set(CaptureRequest.CONTROL_AE_REGIONS, regions)
                builder.set(CaptureRequest.CONTROL_AWB_REGIONS, regions)
                if (hasAf()) {
                    builder.set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_AUTO)
                    builder.set(CaptureRequest.CONTROL_AF_TRIGGER, CaptureRequest.CONTROL_AF_TRIGGER_START)
                }
                builder.set(CaptureRequest.CONTROL_AE_PRECAPTURE_TRIGGER, CaptureRequest.CONTROL_AE_PRECAPTURE_TRIGGER_START)
                builder.set(CaptureRequest.SCALER_CROP_REGION, crop)
                session.capture(builder.build(), null, handler)
                tapRegions = regions
                aeAwbLock = true
                manualFocusDiopters = -1f
                applyRepeatingRequest()
            } catch (t: Throwable) {
                Log.w(TAG, "focus point error: ${t.message}")
            }
        }
    }

    fun setFocusDistance(flags: Int, distance: Float) {
        if ((flags and 1) != 0 && distance >= 0f && maxFocusDistance > 0f) {
            val d = distance.coerceIn(0f, 1f)
            manualFocusDiopters = (1f - d) * maxFocusDistance
        } else {
            manualFocusDiopters = -1f
        }
        tapRegions = null
        postControl {}
    }

    fun stop() {
        if (!running && encoder == null) return
        running = false
        val camHandler = cameraHandler
        if (camHandler != null) {
            val done = CountDownLatch(1)
            camHandler.post {
                runCatching { captureSession?.stopRepeating() }
                runCatching { captureSession?.close() }
                runCatching { cameraDevice?.close() }
                captureSession = null
                cameraDevice = null
                done.countDown()
            }
            runCatching { done.await(1500, TimeUnit.MILLISECONDS) }
            cameraThread?.quitSafely()
            cameraThread = null
            cameraHandler = null
        }
        val out = outputThread
        outputThread = null
        if (out != null && out !== Thread.currentThread()) runCatching { out.join(1500) }
        val codec = encoder
        encoder = null
        if (codec != null) {
            runCatching { codec.stop() }
            runCatching { codec.release() }
        }
        val rHandler = renderHandler
        if (rHandler != null) {
            val done = CountDownLatch(1)
            rHandler.post {
                runCatching { surfaceTexture?.setOnFrameAvailableListener(null) }
                runCatching { surfaceTexture?.release() }
                surfaceTexture = null
                runCatching { cameraSurface?.release() }
                cameraSurface = null
                if (program != 0) GLES20.glDeleteProgram(program)
                program = 0
                runCatching { EGL14.eglMakeCurrent(eglDisplay, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT) }
                runCatching { if (eglSurface != EGL14.EGL_NO_SURFACE) EGL14.eglDestroySurface(eglDisplay, eglSurface) }
                runCatching { if (eglContext != EGL14.EGL_NO_CONTEXT) EGL14.eglDestroyContext(eglDisplay, eglContext) }
                runCatching { EGL14.eglReleaseThread() }
                runCatching { EGL14.eglTerminate(eglDisplay) }
                eglDisplay = EGL14.EGL_NO_DISPLAY
                eglContext = EGL14.EGL_NO_CONTEXT
                eglSurface = EGL14.EGL_NO_SURFACE
                done.countDown()
            }
            runCatching { done.await(1500, TimeUnit.MILLISECONDS) }
            renderThread?.quitSafely()
            renderThread = null
            renderHandler = null
        }
        runCatching { encoderInputSurface?.release() }
        encoderInputSurface = null
        pendingConfig = null
    }

    companion object {
        private const val TAG = "PwVideo"
        private const val EGL_RECORDABLE_ANDROID = 0x3142
    }
}
