package id.web.studyworkchillsleep.phoneaswebcam

import java.io.BufferedInputStream
import java.io.DataInputStream
import java.io.EOFException
import java.io.IOException
import java.net.Socket
import java.net.SocketTimeoutException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.SecureRandom

/** One desktop host TCP session on port 4699. */
class Session(private val socket: Socket, private val host: Host) {
    interface Host {
        fun passcode(): String
        fun deviceBlockFrame(): ByteArray
        fun formatListFrame(): ByteArray
        fun cameraListFrame(): ByteArray?
        fun log(message: String)
        fun onSessionOpened(session: Session)
        fun onSessionClosed(session: Session)
        fun onFormatSelect(session: Session, selection: Proto.FormatSelect)
        fun onButton(button: Int, valueBits: Int)
        fun onFocusPoint(x: Float, y: Float, afUnlockContinuous: Boolean)
        fun onFocusDistance(flags: Int, distance: Float)
    }

    private val output = socket.getOutputStream()
    private val writeLock = Any()
    private val random = SecureRandom()

    @Volatile var closed = false
        private set
    @Volatile var authOk = false
        private set
    @Volatile private var authRequired = false
    private var challenge = 0L
    private var passHash = 0L

    @Volatile var lastAckTs = -1f
        private set
    private var openedNotified = false

    private var thread: Thread? = null

    private fun notifyOpened() {
        if (!openedNotified && authOk) {
            openedNotified = true
            host.onSessionOpened(this)
        }
    }

    fun start() {
        if (thread != null) return
        thread = Thread({ run() }, "pw-session").also {
            it.isDaemon = true
            it.start()
        }
    }

    fun close() {
        if (closed) return
        closed = true
        runCatching { socket.close() }
    }

    fun sendFrame(frame: ByteArray): Boolean {
        synchronized(writeLock) {
            if (closed) return false
            return try {
                output.write(frame)
                output.flush()
                true
            } catch (_: IOException) {
                close()
                false
            }
        }
    }

    fun sendVideo(ptsSeconds: Float, data: ByteArray) {
        if (closed) return
        try {
            sendFrame(Proto.videoFrame(ptsSeconds, data))
        } catch (t: Throwable) {
            host.log("video send error: ${t.message}")
        }
    }

    fun sendAudio(opus: ByteArray) {
        if (closed) return
        try {
            sendFrame(Proto.audioFrame(opus))
        } catch (t: Throwable) {
            host.log("audio send error: ${t.message}")
        }
    }

    fun sendControl(frame: ByteArray) {
        if (!closed) sendFrame(frame)
    }

    /** Pacing: if the host's ack is behind prevTs, wait up to 100 ms for it. */
    fun pace(prevTs: Float, currentTs: Float) {
        if (currentTs == 0f) return
        val deadline = System.nanoTime() + 100_000_000L
        while (!closed) {
            val ack = lastAckTs
            if (ack < 0f || ack >= prevTs) return
            if (System.nanoTime() >= deadline) return
            try {
                Thread.sleep(2)
            } catch (_: InterruptedException) {
                Thread.currentThread().interrupt()
                return
            }
        }
    }

    private fun run() {
        try {
            socket.tcpNoDelay = true
            socket.soTimeout = 5000
            val pass = host.passcode()
            passHash = Proto.passcodeHash(pass)
            authRequired = passHash != 0L
            authOk = !authRequired
            if (authRequired) {
                challenge = random.nextLong()
                if (!sendFrame(Proto.challenge(challenge))) return
            }
            if (!sendFrame(host.deviceBlockFrame())) return
            if (!sendFrame(host.formatListFrame())) return
            host.cameraListFrame()?.let { sendFrame(it) }
            notifyOpened()

            val input = DataInputStream(BufferedInputStream(socket.getInputStream()))
            val header = ByteArray(4)
            var lastRxNs = System.nanoTime()
            while (!closed) {
                try {
                    input.readFully(header)
                    lastRxNs = System.nanoTime()
                } catch (_: SocketTimeoutException) {
                    // Idle timeout: unauthenticated or silent peers must not hold
                    // the session (and suppress discovery) indefinitely.
                    if (System.nanoTime() - lastRxNs > 10_000_000_000L) break
                    continue
                } catch (_: EOFException) {
                    break
                }
                val word = ByteBuffer.wrap(header).order(ByteOrder.LITTLE_ENDIAN).int
                val total = word and 0x00FFFFFF
                val type = (word ushr 24) and 0xFF
                if (total < 4 || total > Proto.MAX_FRAME_LEN) break
                val payload = ByteArray(total - 4)
                if (payload.isNotEmpty()) input.readFully(payload)
                lastRxNs = System.nanoTime()
                if (!handleFrame(type, payload)) break
            }
        } catch (t: Throwable) {
            if (!closed) host.log("session error: ${t.message}")
        } finally {
            close()
            host.onSessionClosed(this)
        }
    }

    private fun handleFrame(type: Int, payload: ByteArray): Boolean {
        if (type == Proto.TYPE_CHALLENGE) {
            if (!authRequired) return true
            val reply = Proto.parseChallengeReply(payload) ?: return false
            if (reply == (challenge xor passHash)) {
                authOk = true
                host.log("passcode verified")
                notifyOpened()
                return true
            }
            host.log("passcode rejected; closing session")
            return false
        }
        // Every other state-changing/control frame is gated until auth succeeds.
        if (!authOk) return false
        when (type) {
            Proto.TYPE_HOST_CONSTANTS -> {
                val c = Proto.parseHostConstants(payload)
                if (c != null) host.log("host constants ${c.first}/${c.second}")
            }
            Proto.TYPE_DIAGNOSTIC -> {}
            Proto.TYPE_HANDSHAKE_ACK -> {}
            Proto.TYPE_TIMING -> {
                Proto.parseTimingAck(payload)?.let { ack ->
                    if (ack.echoTs.isFinite()) lastAckTs = ack.echoTs
                }
            }
            Proto.TYPE_FORMAT_SELECT -> {
                val selection = Proto.parseFormatSelect(payload)
                if (selection != null) host.onFormatSelect(this, selection) else host.log("invalid 0x0b format select")
            }
            Proto.TYPE_BUTTON -> Proto.parseButton(payload)?.let { host.onButton(it.first, it.second) }
            Proto.TYPE_FOCUS_POINT -> Proto.parseFocusPoint(payload)?.let {
                host.onFocusPoint(it.x, it.y, it.afUnlockContinuous)
            }
            Proto.TYPE_FOCUS_DISTANCE -> Proto.parseFocusDistance(payload)?.let {
                host.onFocusDistance(it.flags, it.distance)
            }
            else -> {}
        }
        return true
    }
}
