package id.web.studyworkchillsleep.phoneaswebcam

/** JNI wrapper around libopus (48 kHz mono, 20 ms = 960 sample frames). */
class OpusEncoder : AutoCloseable {
    private var handle: Long = 0L

    init {
        System.loadLibrary("opus_jni")
        handle = nativeCreate()
    }

    val isValid: Boolean get() = handle != 0L

    @Synchronized
    fun encode(pcm: ShortArray, samples: Int): ByteArray? {
        if (handle == 0L) return null
        val out = ByteArray(4000)
        val written = nativeEncode(handle, pcm, samples, out)
        return if (written > 0) out.copyOf(written) else null
    }

    @Synchronized
    override fun close() {
        if (handle != 0L) {
            nativeDestroy(handle)
            handle = 0L
        }
    }

    private external fun nativeCreate(): Long
    private external fun nativeEncode(handle: Long, pcm: ShortArray, samples: Int, out: ByteArray): Int
    private external fun nativeDestroy(handle: Long)
}
