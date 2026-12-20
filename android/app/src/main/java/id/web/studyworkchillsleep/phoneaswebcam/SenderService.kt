package id.web.studyworkchillsleep.phoneaswebcam

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.graphics.SurfaceTexture
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraManager
import android.media.MediaCodecList
import android.net.wifi.WifiManager
import android.os.BatteryManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import java.net.ServerSocket
import java.net.Socket
import java.security.SecureRandom
import java.util.Locale
import java.util.concurrent.atomic.AtomicInteger

/** Foreground service hosting discovery, TCP servers, the active session and
 * camera/audio pipelines for the phone-as-webcam Android sender. */
class SenderService : Service(), Session.Host {

    companion object {
        const val ACTION_START = "id.web.studyworkchillsleep.phoneaswebcam.START"
        const val ACTION_STOP = "id.web.studyworkchillsleep.phoneaswebcam.STOP"
        const val EXTRA_PASSCODE = "passcode"
        private const val TAG = "PwSender"
        private const val CHANNEL_ID = "pw_sender"
        private const val NOTIFICATION_ID = 4699
        private const val PREFS = "sender"

        @Volatile var statusText: String = "Stopped"
            private set
        @Volatile var orientationStatus: String = ""
            private set
        @Volatile var running: Boolean = false
            private set
        @Volatile var serverReady: Boolean = false
            private set
        const val EXTRA_DEVICE_NAME = "device_name"
    }

    private lateinit var cameraManager: CameraManager
    private lateinit var prefs: android.content.SharedPreferences
    private val logLines = ArrayDeque<String>()

    private var uid = ByteArray(16)
    private lateinit var uidHex: String
    private var deviceBlock = ByteArray(0)
    private var deviceName = "phone-as-webcam"

    private var cameraIds: List<String> = emptyList()
    private var cameraNames: List<String> = emptyList()
    @Volatile private var currentCameraIndex = 0
    private var formats: List<Proto.FormatEntry> = emptyList()

    private var discovery: Discovery? = null
    private val serviceRunning = AtomicInteger(0)
    private var server4697: ServerSocket? = null
    private var server4699: ServerSocket? = null
    private var activeSession: Session? = null
    private val sessionLock = Any()

    @Volatile private var videoPipeline: VideoPipeline? = null
    private var audioPipeline: AudioPipeline? = null
    private val streamLock = Any()
    private val streamGeneration = AtomicInteger(0)
    @Volatile private var currentSelection: Proto.FormatSelect? = null

    private var wakeLock: PowerManager.WakeLock? = null
    private var multicastLock: WifiManager.MulticastLock? = null
    private var telemetryThread: Thread? = null
    @Volatile private var telemetryRunning = false

    private val orientationLock = Any()
    private val deviceBlockLock = Any()
    private val orientationTracker = OrientationTracker()
    private var sensorManager: SensorManager? = null
    private var orientationListener: SensorEventListener? = null
    @Volatile private var orientationTracking = false
    private var fallbackOrientationLogged = false
    private var fallbackReasonLogged = false
    @Volatile private var lastEffectiveRotation = 0

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        cameraManager = getSystemService(Context.CAMERA_SERVICE) as CameraManager
        prefs = getSharedPreferences(PREFS, MODE_PRIVATE)
        loadOrCreateUid()
        applyDeviceName(prefs.getString("device_name", null) ?: Build.MODEL)
        createNotificationChannel()
        enumerateCameras()
    }

    private fun applyDeviceName(raw: String?) {
        val cleaned = raw?.filter { !it.isISOControl() }
        val name = cleaned?.trim()?.takeIf { it.isNotEmpty() }
            ?: Build.MODEL?.takeIf { it.isNotBlank() }
            ?: "Android"
        synchronized(deviceBlockLock) {
            deviceName = name
            deviceBlock = Proto.deviceBlock(uid, name)
        }
    }

    private fun logStatus(message: String) {
        Log.i(TAG, message)
        synchronized(logLines) {
            logLines.addFirst(message)
            while (logLines.size > 8) logLines.removeLast()
        }
        statusText = message
    }

    private fun loadOrCreateUid() {
        val stored = prefs.getString("uid", null)
        if (stored != null && stored.length == 32) {
            val bytes = ByteArray(16)
            var ok = true
            for (i in 0 until 16) {
                val hi = Character.digit(stored[i * 2], 16)
                val lo = Character.digit(stored[i * 2 + 1], 16)
                if (hi < 0 || lo < 0) { ok = false; break }
                bytes[i] = ((hi shl 4) or lo).toByte()
            }
            if (ok) {
                uid = bytes
                uidHex = stored.uppercase()
                return
            }
        }
        val bytes = ByteArray(16)
        SecureRandom().nextBytes(bytes)
        uid = bytes
        uidHex = bytes.joinToString("") { "%02X".format(it) }
        prefs.edit().putString("uid", uidHex).apply()
    }

    private fun hasPermission(permission: String): Boolean =
        checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED

    private fun findEncoder(mime: String, width: Int, height: Int): Boolean {
        val list = MediaCodecList(MediaCodecList.REGULAR_CODECS)
        for (info in list.codecInfos) {
            if (!info.isEncoder) continue
            if (!info.supportedTypes.any { it.equals(mime, ignoreCase = true) }) continue
            val caps = info.getCapabilitiesForType(mime)
            val vc = caps.videoCapabilities ?: continue
            if (vc.isSizeSupported(width, height) && vc.areSizeAndRateSupported(width, height, 30.0)) return true
        }
        return false
    }

    private fun hasHevcEncoder(width: Int, height: Int): Boolean {
        return try {
            findEncoder("video/hevc", width, height)
        } catch (_: Throwable) {
            false
        }
    }

    private fun enumerateCameras() {
        try {
            val ids = cameraManager.cameraIdList.toList()
            cameraIds = ids
            cameraNames = ids.map { id ->
                val ch = cameraManager.getCameraCharacteristics(id)
                val facing = ch.get(CameraCharacteristics.LENS_FACING)
                when (facing) {
                    CameraCharacteristics.LENS_FACING_BACK -> "Back Camera"
                    CameraCharacteristics.LENS_FACING_FRONT -> "Front Camera"
                    else -> "Camera $id"
                }
            }
            var index = ids.indexOfFirst { id ->
                cameraManager.getCameraCharacteristics(id).get(CameraCharacteristics.LENS_FACING) == CameraCharacteristics.LENS_FACING_BACK
            }
            if (index < 0) index = 0
            currentCameraIndex = index
            refreshFormats()
            val names = if (cameraNames.isEmpty()) listOf("Camera") else cameraNames
            logStatus("Ready: $deviceName (${ids.size} camera(s), ${formats.size} formats)")
        } catch (t: Throwable) {
            logStatus("Camera enumeration failed: ${t.message}")
        }
    }

    private fun refreshFormats() {
        if (cameraIds.isEmpty()) {
            formats = emptyList()
            return
        }
        val id = cameraIds.getOrNull(currentCameraIndex) ?: cameraIds[0]
        val result = mutableListOf<Proto.FormatEntry>()
        try {
            val ch = cameraManager.getCameraCharacteristics(id)
            val map = ch.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
            val sizes = map?.getOutputSizes(SurfaceTexture::class.java)?.map { it.width to it.height }?.toSet().orEmpty()
            val preferred = listOf(1920 to 1080, 1280 to 720, 1280 to 960, 640 to 480, 640 to 360)
            for ((w, h) in preferred) {
                if (sizes.isNotEmpty() && (w to h) !in sizes) continue
                if (findEncoder("video/avc", w, h) || findEncoder("video/hevc", w, h)) {
                    result.add(Proto.FormatEntry(w, h, 30f))
                }
            }
            if (result.isEmpty()) {
                for ((w, h) in preferred) result.add(Proto.FormatEntry(w, h, 30f))
            }
        } catch (t: Throwable) {
            Log.w(TAG, "format query failed: ${t.message}")
            for ((w, h) in listOf(1280 to 720, 640 to 480)) result.add(Proto.FormatEntry(w, h, 30f))
        }
        formats = result
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                stopSelf()
                return START_NOT_STICKY
            }
            ACTION_START -> {
                val pass = intent.getStringExtra(EXTRA_PASSCODE) ?: prefs.getString("passcode", "") ?: ""
                val editor = prefs.edit().putString("passcode", pass)
                intent.getStringExtra(EXTRA_DEVICE_NAME)?.let { name ->
                    val stored = name.trim().takeIf { it.isNotEmpty() } ?: "Android"
                    editor.putString("device_name", stored)
                    applyDeviceName(stored)
                }
                editor.apply()
                if (!running) startSender()
            }
        }
        return START_NOT_STICKY
    }

    private fun startSender() {
        if (!hasPermission(Manifest.permission.CAMERA)) {
            logStatus("Camera permission is required")
            stopSelf()
            return
        }
        running = true
        statusText = "Starting…"
        serverReady = false
        startForegroundCompat()
        acquireLocks()
        synchronized(deviceBlockLock) {
            deviceBlock = Proto.deviceBlock(uid, deviceName)
        }
        val d = Discovery(this, uid, uidHex, deviceName) { msg -> log(msg) }
        discovery = d
        d.start()
        startServer4697()
        startServer4699()
        logStatus("Advertising as $deviceName ($uidHex) on port 4699")
    }

    private fun createNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            val channel = NotificationChannel(CHANNEL_ID, "phone-as-webcam", NotificationManager.IMPORTANCE_LOW)
            channel.description = "phone-as-webcam sender — Nothing in between."
            nm.createNotificationChannel(channel)
        }
    }

    private fun buildNotification(): Notification {
        val stopIntent = Intent(this, SenderService::class.java).setAction(ACTION_STOP)
        val flags = PendingIntent.FLAG_UPDATE_CURRENT or (if (Build.VERSION.SDK_INT >= 23) PendingIntent.FLAG_IMMUTABLE else 0)
        val stopPending = PendingIntent.getService(this, 1, stopIntent, flags)
        val openIntent = Intent(this, MainActivity::class.java)
        val openPending = PendingIntent.getActivity(this, 2, openIntent, flags)
        val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(this, CHANNEL_ID)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(this)
        }
        val content = if (orientationStatus.isNotBlank()) "$statusText · $orientationStatus" else statusText
        return builder
            .setContentTitle("phone-as-webcam")
            .setContentText(content)
            .setSmallIcon(R.drawable.ic_stat_paw)
            .setColor(0xFFFF4F1F.toInt())
            .setContentIntent(openPending)
            .setOngoing(true)
            .addAction(
                @Suppress("DEPRECATION")
                Notification.Action.Builder(android.R.drawable.ic_menu_close_clear_cancel, "Stop", stopPending).build()
            )
            .build()
    }

    private fun startForegroundCompat() {
        val notification = buildNotification()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            var types = ServiceInfo.FOREGROUND_SERVICE_TYPE_CAMERA
            if (hasPermission(Manifest.permission.RECORD_AUDIO)) {
                types = types or ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
            }
            startForeground(NOTIFICATION_ID, notification, types)
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
    }

    private fun updateNotification() {
        if (!running) return
        runCatching {
            val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            nm.notify(NOTIFICATION_ID, buildNotification())
        }
    }

    private fun acquireLocks() {
        try {
            val pm = getSystemService(Context.POWER_SERVICE) as PowerManager
            val wl = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "phone-as-webcam:sender")
            wl.setReferenceCounted(false)
            wl.acquire()
            wakeLock = wl
        } catch (_: Throwable) {}
        try {
            val wm = applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager
            val ml = wm?.createMulticastLock("phone-as-webcam-sender")
            ml?.setReferenceCounted(false)
            ml?.acquire()
            multicastLock = ml
        } catch (_: Throwable) {}
    }

    private fun releaseLocks() {
        runCatching { if (wakeLock?.isHeld == true) wakeLock?.release() }
        wakeLock = null
        runCatching { if (multicastLock?.isHeld == true) multicastLock?.release() }
        multicastLock = null
    }

    private fun startServer4697() {
        val t = Thread({
            try {
                val server = ServerSocket()
                server.reuseAddress = true
                server.bind(java.net.InetSocketAddress(4697))
                server4697 = server
                while (running) {
                    val client = try { server.accept() } catch (_: Throwable) { break }
                    Thread({
                        try {
                            client.soTimeout = 1500
                            val block = synchronized(deviceBlockLock) { deviceBlock }
                client.getOutputStream().apply { write(block); flush() }
                            // Give the peer a moment to read before closing (avoid RST).
                            runCatching { client.inputStream.read() }
                        } catch (_: Throwable) {
                        } finally {
                            runCatching { client.close() }
                        }
                    }, "pw-4697").start()
                }
            } catch (t: Throwable) {
                if (running) Log.w(TAG, "4697 server error: ${t.message}")
            }
        }, "pw-server-4697").also { it.isDaemon = true; it.start() }
    }

    private fun startServer4699() {
        val t = Thread({
            try {
                val server = ServerSocket()
                server.reuseAddress = true
                server.bind(java.net.InetSocketAddress(4699))
                if (!running) {
                    runCatching { server.close() }
                    return@Thread
                }
                server4699 = server
                serverReady = true
                while (running) {
                    val client = try { server.accept() } catch (_: Throwable) { break }
                    onClientAccepted(client)
                }
            } catch (t: Throwable) {
                serverReady = false
                if (running) Log.w(TAG, "4699 server error: ${t.message}")
            }
        }, "pw-server-4699").also { it.isDaemon = true; it.start() }
    }

    private fun onClientAccepted(socket: Socket) {
        synchronized(sessionLock) {
            val old = activeSession
            if (old != null) {
                runCatching { old.close() }
            }
            val session = Session(socket, this)
            activeSession = session
            discovery?.stop()
            stopStreaming()
            session.start()
        }
    }

    override fun onSessionOpened(session: Session) {
        logStatus("Host connected")
        startTelemetry()
        updateNotification()
    }

    override fun onSessionClosed(session: Session) {
        var wasActive = false
        synchronized(sessionLock) {
            if (activeSession === session) {
                activeSession = null
                wasActive = true
                stopStreaming()
                stopTelemetry()
                discovery?.start()
                if (running) {
                    logStatus("Host disconnected; advertising again")
                    updateNotification()
                }
            }
        }
        if (!wasActive) return
    }

    override fun passcode(): String = prefs.getString("passcode", "") ?: ""

    override fun deviceBlockFrame(): ByteArray = synchronized(deviceBlockLock) { deviceBlock }

    override fun formatListFrame(): ByteArray {
        val audioAvailable = hasPermission(Manifest.permission.RECORD_AUDIO) && AudioPipeline.isSupported()
        val hevc = formats.isNotEmpty() && hasHevcEncoder(formats[0].width, formats[0].height)
        return Proto.formatList(audioAvailable, hevc, formats)
    }

    override fun cameraListFrame(): ByteArray? {
        if (cameraIds.isEmpty()) return null
        return Proto.cameraList(cameraNames, currentCameraIndex)
    }

    override fun log(message: String) {
        logStatus(message)
    }

    override fun onFormatSelect(session: Session, selection: Proto.FormatSelect) {
        Thread({ startStreaming(session, selection) }, "pw-stream-start").start()
    }

    private fun startStreaming(session: Session, selection: Proto.FormatSelect) {
        val gen = streamGeneration.incrementAndGet()
        synchronized(streamLock) {
            if (activeSession !== session) return
            stopMediaLocked()
            if (gen != streamGeneration.get()) return
            currentSelection = selection
            if (cameraIds.isEmpty()) {
                logStatus("No camera available")
                stopOrientationTracking()
                return
            }
            val cameraId = cameraIds[currentCameraIndex.coerceIn(0, cameraIds.size - 1)]
            try {
                val video = VideoPipeline(
                    applicationContext, cameraId, selection.codec, selection.width, selection.height,
                    selection.fps.toInt().coerceIn(1, 60),
                    onConfig = { cfg -> activeSession?.sendVideo(0f, cfg) },
                    onFrame = { pts, data, s -> s.sendVideo(pts, data) },
                    sessionRef = { activeSession },
                    onError = { err -> logStatus("video: $err") }
                )
                prepareVideoOrientation(video)
                video.start()
                synchronized(orientationLock) {
                    videoPipeline = video
                    applyOrientationLocked(video)
                }
                startOrientationTracking()
                if (selection.audioEnable && hasPermission(Manifest.permission.RECORD_AUDIO) && AudioPipeline.isSupported()) {
                    val audio = AudioPipeline(
                        onPacket = { opus -> activeSession?.sendAudio(opus) },
                        onError = { err -> logStatus("audio: $err") }
                    )
                    audio.start()
                    audioPipeline = audio
                }
                logStatus("Streaming ${selection.width}x${selection.height}@${selection.fps.toInt()} ${if (selection.codec == 2) "HEVC" else "H.264"}")
                updateNotification()
                sendInitialStates()
            } catch (t: Throwable) {
                Log.e(TAG, "startStreaming failed", t)
                logStatus("Video start failed: ${t.message}")
                stopMediaLocked()
                stopOrientationTracking()
            }
        }
    }

    private fun prepareVideoOrientation(video: VideoPipeline) {
        synchronized(orientationLock) {
            applyOrientationLocked(video)
        }
    }

    /** Apply the stable sensor rotation (or display fallback) to [video]. Caller holds orientationLock. */
    private fun applyOrientationLocked(video: VideoPipeline) {
        val stable = orientationTracker.rotationDegrees
        video.setSensorOrientationDegrees(stable)
        if (stable != null) {
            lastEffectiveRotation = stable
            orientationStatus = "orientation $stable° (${OrientationMath.SOURCE_SENSOR})"
        } else {
            val fallback = video.currentRotationDegrees()
            lastEffectiveRotation = fallback
            orientationStatus = "orientation $fallback° (${OrientationMath.SOURCE_FALLBACK})"
            if (!fallbackOrientationLogged) {
                fallbackOrientationLogged = true
                Log.i(TAG, "Orientation none -> $fallback (source=${OrientationMath.SOURCE_FALLBACK}, settled=${fallback} deg; display rotation)")
            }
        }
    }

    private fun pickOrientationSensor(sm: SensorManager): Sensor? {
        for (type in intArrayOf(Sensor.TYPE_GRAVITY, Sensor.TYPE_ACCELEROMETER)) {
            val wakeUp = try { sm.getDefaultSensor(type, true) } catch (_: Throwable) { null }
            if (wakeUp != null) return wakeUp
            val regular = try { sm.getDefaultSensor(type) } catch (_: Throwable) { null }
            if (regular != null) return regular
        }
        return null
    }

    private fun startOrientationTracking() {
        synchronized(orientationLock) {
            if (orientationTracking) return
            val sm = getSystemService(Context.SENSOR_SERVICE) as? SensorManager
            if (sm == null) {
                logOrientationFallback("no sensor manager")
                return
            }
            val sensor = pickOrientationSensor(sm)
            if (sensor == null) {
                logOrientationFallback("no gravity/accelerometer sensor")
                return
            }
            val tracker = orientationTracker
            val listener = object : SensorEventListener {
                override fun onSensorChanged(event: SensorEvent) {
                    val v = event.values
                    if (v == null || v.size < 3) return
                    var commit: OrientationCommit? = null
                    var oldRotation = 0
                    synchronized(orientationLock) {
                        if (!orientationTracking || orientationListener !== this) return
                        val c = tracker.onGravity(v[0], v[1], v[2], SystemClock.elapsedRealtime()) ?: return
                        oldRotation = lastEffectiveRotation
                        lastEffectiveRotation = c.rotationDegrees
                        orientationStatus = "orientation ${c.rotationDegrees}° (${c.source})"
                        videoPipeline?.setSensorOrientationDegrees(c.rotationDegrees)
                        commit = c
                    }
                    val c = commit ?: return
                    val settled = String.format(Locale.US, "%.1f", c.settledAngleDegrees)
                    Log.i(TAG, "Orientation $oldRotation -> ${c.rotationDegrees} (source=${c.source}, settled=$settled deg)")
                    updateNotification()
                }

                override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) {}
            }
            sensorManager = sm
            orientationListener = listener
            orientationTracking = true
            val ok = try {
                sm.registerListener(listener, sensor, SensorManager.SENSOR_DELAY_UI)
            } catch (_: Throwable) {
                false
            }
            if (!ok) {
                sensorManager = null
                orientationListener = null
                orientationTracking = false
                logOrientationFallback("sensor registration failed")
                return
            }
            Log.i(TAG, "Orientation sensor registered: ${sensor.name} (type=${sensor.type}, rate=UI)")
        }
    }

    private fun logOrientationFallback(reason: String) {
        if (fallbackReasonLogged) return
        fallbackReasonLogged = true
        val fallback = videoPipeline?.currentRotationDegrees() ?: lastEffectiveRotation
        Log.i(TAG, "Orientation fallback=$fallback (source=${OrientationMath.SOURCE_FALLBACK}, reason=$reason)")
    }

    private fun stopOrientationTracking() {
        var wasTracking = false
        synchronized(orientationLock) {
            wasTracking = orientationTracking
            orientationTracking = false
            val sm = sensorManager
            val listener = orientationListener
            if (sm != null && listener != null) {
                runCatching { sm.unregisterListener(listener) }
            }
            sensorManager = null
            orientationListener = null
            orientationTracker.reset()
            fallbackOrientationLogged = false
            fallbackReasonLogged = false
            lastEffectiveRotation = 0
            orientationStatus = ""
        }
        if (wasTracking) Log.i(TAG, "Orientation sensor unregistered")
    }

    private fun sendInitialStates() {
        val s = activeSession ?: return
        val v = videoPipeline
        s.sendControl(Proto.button(3, if (v?.isMirrorOn() == true) 1 else 0))
        s.sendControl(Proto.button(4, v?.currentZoom() ?: 0))
        s.sendControl(Proto.button(2, if (v?.isTorchOn() == true) 1 else 0))
        s.sendControl(Proto.button(10, if (audioPipeline != null) 1 else 0))
        s.sendControl(Proto.button(5, if (cameraIds.size > 1) 1 else 0))
        cameraListFrame()?.let { s.sendControl(it) }
    }

    private fun stopMediaLocked() {
        val a = audioPipeline
        audioPipeline = null
        runCatching { a?.stop() }
        val v = videoPipeline
        videoPipeline = null
        runCatching { v?.stop() }
    }

    private fun stopStreaming() {
        streamGeneration.incrementAndGet()
        synchronized(streamLock) {
            stopMediaLocked()
            currentSelection = null
            stopOrientationTracking()
        }
    }

    private fun startTelemetry() {
        telemetryRunning = true
        if (telemetryThread != null) return
        telemetryThread = Thread({
            while (telemetryRunning) {
                try {
                    Thread.sleep(1000)
                } catch (_: InterruptedException) {
                    break
                }
                val s = activeSession ?: continue
                val battery = batteryPercent()
                if (battery >= 0) s.sendControl(Proto.button(13, battery))
                val v = videoPipeline
                if (v != null) {
                    s.sendControl(Proto.button(4, v.currentZoom()))
                }
            }
        }, "pw-telemetry").also { it.isDaemon = true; it.start() }
    }

    private fun stopTelemetry() {
        telemetryRunning = false
        telemetryThread?.interrupt()
        telemetryThread = null
    }

    private fun batteryPercent(): Int {
        return try {
            val filter = android.content.IntentFilter(Intent.ACTION_BATTERY_CHANGED)
            val intent = if (Build.VERSION.SDK_INT >= 33) {
                registerReceiver(null, filter, Context.RECEIVER_NOT_EXPORTED)
            } else {
                registerReceiver(null, filter)
            }
            val level = intent?.getIntExtra(BatteryManager.EXTRA_LEVEL, -1) ?: -1
            val scale = intent?.getIntExtra(BatteryManager.EXTRA_SCALE, 100) ?: 100
            if (level >= 0 && scale > 0) (level * 100 / scale) else -1
        } catch (_: Throwable) {
            -1
        }
    }

    override fun onButton(button: Int, valueBits: Int) {
        val v = videoPipeline
        when (button) {
            1 -> v?.setAeAwbLock(valueBits != 0)
            2 -> {
                val on = v?.toggleTorch() ?: false
                activeSession?.sendControl(Proto.button(2, if (on) 1 else 0))
            }
            3 -> {
                val on = v?.toggleMirror() ?: false
                activeSession?.sendControl(Proto.button(3, if (on) 1 else 0))
            }
            4 -> {
                v?.setZoom(valueBits)
                activeSession?.sendControl(Proto.button(4, valueBits))
            }
            5 -> switchCamera((currentCameraIndex + 1) % maxOf(cameraIds.size, 1))
            10 -> toggleMic()
            14 -> switchCamera(valueBits)
            else -> {}
        }
    }

    private fun switchCamera(index: Int) {
        if (cameraIds.isEmpty()) return
        val next = ((index % cameraIds.size) + cameraIds.size) % cameraIds.size
        if (next == currentCameraIndex) {
            cameraListFrame()?.let { activeSession?.sendControl(it) }
            return
        }
        currentCameraIndex = next
        refreshFormats()
        val session = activeSession
        val selection = currentSelection
        if (session != null && selection != null) {
            Thread({
                startStreaming(session, selection)
                cameraListFrame()?.let { activeSession?.sendControl(it) }
            }, "pw-camera-switch").start()
        } else {
            cameraListFrame()?.let { activeSession?.sendControl(it) }
        }
    }

    private fun toggleMic() {
        val session = activeSession
        synchronized(streamLock) {
            val existing = audioPipeline
            if (existing != null) {
                audioPipeline = null
                runCatching { existing.stop() }
                session?.sendControl(Proto.button(10, 0))
            } else if (hasPermission(Manifest.permission.RECORD_AUDIO) && AudioPipeline.isSupported()) {
                val audio = AudioPipeline(
                    onPacket = { opus -> activeSession?.sendAudio(opus) },
                    onError = { err -> logStatus("audio: $err") }
                )
                audio.start()
                audioPipeline = audio
                session?.sendControl(Proto.button(10, 1))
            } else {
                session?.sendControl(Proto.button(10, 0))
            }
        }
    }

    override fun onFocusPoint(x: Float, y: Float, afUnlockContinuous: Boolean) {
        videoPipeline?.focusPoint(x, y, afUnlockContinuous)
    }

    override fun onFocusDistance(flags: Int, distance: Float) {
        videoPipeline?.setFocusDistance(flags, distance)
    }

    override fun onDestroy() {
        running = false
        serverReady = false
        stopTelemetry()
        streamGeneration.incrementAndGet()
        val session = synchronized(sessionLock) {
            val s = activeSession
            activeSession = null
            s
        }
        runCatching { session?.close() }
        synchronized(streamLock) {
            stopMediaLocked()
            stopOrientationTracking()
        }
        discovery?.stop()
        discovery = null
        runCatching { server4697?.close() }
        runCatching { server4699?.close() }
        server4697 = null
        server4699 = null
        releaseLocks()
        runCatching { stopForeground(true) }
        updateStatusStopped()
        super.onDestroy()
    }

    private fun updateStatusStopped() {
        statusText = "Stopped"
        orientationStatus = ""
        serverReady = false
        running = false
    }
}
