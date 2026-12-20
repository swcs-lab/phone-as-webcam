package id.web.studyworkchillsleep.phoneaswebcam

import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.StandardCharsets

/** Clean-room wire protocol codecs (derived from docs/ANDROID_PROTOCOL_SPEC.md
 * and the project's Rust phone-as-webcam-proto crate). */
object Proto {
    const val TYPE_DEVICE = 0x01
    const val TYPE_RESET = 0x02
    const val TYPE_HANDSHAKE_ACK = 0x04
    const val TYPE_AUDIO = 0x07
    const val TYPE_VIDEO = 0x08
    const val TYPE_TIMING = 0x09
    const val TYPE_FORMAT_LIST = 0x0a
    const val TYPE_FORMAT_SELECT = 0x0b
    const val TYPE_DIAGNOSTIC = 0x0c
    const val TYPE_BUTTON = 0x10
    const val TYPE_HOST_CONSTANTS = 0x11
    const val TYPE_FOCUS_POINT = 0x12
    const val TYPE_CHALLENGE = 0x17
    const val TYPE_CAMERA_LIST = 0x18
    const val TYPE_FOCUS_DISTANCE = 0x19
    const val TYPE_STATUS = 0x1a

    const val MAX_FRAME_LEN = 0x4c4b40
    const val DEVICE_BLOCK_LEN = 0x118
    const val FNV_OFFSET = -3750763034362895579L // 0xcbf29ce484222325
    const val FNV_PRIME = 1099511628211L // 0x100000001b3

    data class FormatEntry(val width: Int, val height: Int, val fps: Float)
    data class FormatSelect(val audioEnable: Boolean, val codec: Int, val width: Int, val height: Int, val fps: Float)
    data class TimingAck(val echoTs: Float, val interval: Float, val renderDuration: Float)
    data class FocusPoint(val x: Float, val y: Float, val afUnlockContinuous: Boolean)
    data class FocusDistance(val flags: Int, val distance: Float)

    fun fnv1a64(bytes: ByteArray): Long {
        var hash = FNV_OFFSET
        for (b in bytes) {
            hash = hash xor ((b.toLong() and 0xffL))
            hash *= FNV_PRIME
        }
        return hash
    }

    fun passcodeHash(passcode: String): Long =
        if (passcode.isEmpty()) 0L else fnv1a64(passcode.toByteArray(StandardCharsets.UTF_8))

    fun encodeFrame(type: Int, payload: ByteArray): ByteArray {
        val total = 4 + payload.size
        require(total <= MAX_FRAME_LEN) { "frame too long: $total" }
        val out = ByteArray(total)
        ByteBuffer.wrap(out).order(ByteOrder.LITTLE_ENDIAN)
            .putInt(((type and 0xff) shl 24) or total)
            .put(payload)
        return out
    }

    fun headerOnly(type: Int): ByteArray = encodeFrame(type, ByteArray(0))

    /** 0x118-byte device block used for UDP, TCP 4697 and session 0x01. */
    fun deviceBlock(uid: ByteArray, name: String): ByteArray {
        require(uid.size == 16)
        val block = ByteArray(DEVICE_BLOCK_LEN)
        val buf = ByteBuffer.wrap(block).order(ByteOrder.LITTLE_ENDIAN)
        buf.putInt((TYPE_DEVICE shl 24) or DEVICE_BLOCK_LEN)
        buf.put(uid)
        buf.putShort(2) // category
        buf.putShort(2) // constant (ignored by hosts)
        val nameBytes = truncateUtf8(name, 255)
        System.arraycopy(nameBytes, 0, block, 0x18, nameBytes.size)
        return block
    }

    fun formatList(audioAvailable: Boolean, hevcAdvertised: Boolean, formats: List<FormatEntry>): ByteArray {
        val payload = ByteBuffer.allocate(8 + 12 * formats.size).order(ByteOrder.LITTLE_ENDIAN)
        var flags = 0
        if (audioAvailable) flags = flags or 1
        if (hevcAdvertised) flags = flags or (1 shl 16)
        payload.putInt(flags)
        payload.putInt(formats.size)
        for (f in formats) {
            payload.putInt(f.width)
            payload.putInt(f.height)
            payload.putFloat(f.fps)
        }
        return encodeFrame(TYPE_FORMAT_LIST, payload.array())
    }

    fun parseFormatSelect(payload: ByteArray): FormatSelect? {
        if (payload.size != 20) return null
        val b = ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN)
        val audio = b.int != 0
        val codec = b.int
        val w = b.int
        val h = b.int
        val fps = b.float
        if (codec != 1 && codec != 2) return null
        if (w <= 0 || h <= 0 || w > 8192 || h > 8192 || (w % 2) != 0 || (h % 2) != 0) return null
        if (!fps.isFinite() || fps <= 0f || fps > 120f) return null
        return FormatSelect(audio, codec, w, h, fps)
    }

    private fun truncateUtf8(text: String, maxBytes: Int): ByteArray {
        val bytes = text.toByteArray(StandardCharsets.UTF_8)
        if (bytes.size <= maxBytes) return bytes
        var end = maxBytes
        // Back up to a UTF-8 code-point boundary.
        while (end > 0 && (bytes[end].toInt() and 0xC0) == 0x80) end--
        return bytes.copyOf(end)
    }

    fun cameraList(names: List<String>, currentIdx: Int): ByteArray {
        val payload = ByteArray(8 + 0x100 * names.size)
        val buf = ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN)
        buf.putInt(names.size)
        buf.putInt(currentIdx)
        var offset = 8
        for (name in names) {
            val bytes = truncateUtf8(name, 255)
            System.arraycopy(bytes, 0, payload, offset, bytes.size)
            offset += 0x100
        }
        return encodeFrame(TYPE_CAMERA_LIST, payload)
    }

    fun challenge(challenge: Long): ByteArray {
        val payload = ByteBuffer.allocate(12).order(ByteOrder.LITTLE_ENDIAN)
        payload.putInt(0)
        payload.putLong(challenge)
        return encodeFrame(TYPE_CHALLENGE, payload.array())
    }

    fun parseChallengeReply(payload: ByteArray): Long? {
        if (payload.size != 12) return null
        return ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN).getLong(4)
    }

    fun button(button: Int, valueBits: Int): ByteArray {
        val payload = ByteBuffer.allocate(8).order(ByteOrder.LITTLE_ENDIAN)
        payload.putInt(button)
        payload.putInt(valueBits)
        return encodeFrame(TYPE_BUTTON, payload.array())
    }

    fun parseButton(payload: ByteArray): Pair<Int, Int>? {
        if (payload.size != 8) return null
        val b = ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN)
        return Pair(b.int, b.int)
    }

    fun parseFocusPoint(payload: ByteArray): FocusPoint? {
        if (payload.size != 8 && payload.size != 12) return null
        val b = ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN)
        val x = b.float
        val y = b.float
        val af = if (payload.size >= 12) b.int else 0
        if (!x.isFinite() || !y.isFinite() || x < 0f || x > 1f || y < 0f || y > 1f) return null
        if (af != 0 && af != 1) return null
        return FocusPoint(x, y, af == 1)
    }

    fun parseFocusDistance(payload: ByteArray): FocusDistance? {
        if (payload.size != 8) return null
        val b = ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN)
        val flags = b.int
        val dist = b.float
        if (!dist.isFinite()) return null
        return FocusDistance(flags, dist)
    }

    fun parseTimingAck(payload: ByteArray): TimingAck? {
        if (payload.size != 12) return null
        val b = ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN)
        return TimingAck(b.float, b.float, b.float)
    }

    fun parseHostConstants(payload: ByteArray): Pair<Int, Int>? {
        if (payload.size != 8) return null
        val b = ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN)
        return Pair(b.int, b.int)
    }

    fun audioFrame(opus: ByteArray): ByteArray {
        val payload = ByteArray(4 + opus.size)
        ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN).putInt(0)
        System.arraycopy(opus, 0, payload, 4, opus.size)
        return encodeFrame(TYPE_AUDIO, payload)
    }

    fun videoFrame(ptsSeconds: Float, data: ByteArray): ByteArray {
        val payload = ByteArray(4 + data.size)
        ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN).putFloat(ptsSeconds)
        System.arraycopy(data, 0, payload, 4, data.size)
        return encodeFrame(TYPE_VIDEO, payload)
    }
}
