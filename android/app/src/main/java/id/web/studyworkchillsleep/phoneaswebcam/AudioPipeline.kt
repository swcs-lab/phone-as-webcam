package id.web.studyworkchillsleep.phoneaswebcam

import android.annotation.SuppressLint
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.Process
import java.util.concurrent.atomic.AtomicBoolean

/** Captures 48 kHz mono PCM16 with AudioRecord and emits 20 ms Opus packets. */
class AudioPipeline(
    private val onPacket: (ByteArray) -> Unit,
    private val onError: (String) -> Unit
) {
    private val running = AtomicBoolean(false)
    private var thread: Thread? = null
    @Volatile private var record: AudioRecord? = null

    fun start() {
        if (!running.compareAndSet(false, true)) return
        thread = Thread({ loop() }, "pw-audio").also { it.start() }
    }

    fun stop() {
        running.set(false)
        val rec = record
        record = null
        runCatching { rec?.stop() }
        val t = thread
        thread = null
        if (t != null && t !== Thread.currentThread()) {
            runCatching { t.join(1500) }
        }
        runCatching { rec?.release() }
    }

    @SuppressLint("MissingPermission")
    private fun createRecord(): AudioRecord? {
        val minBuffer = AudioRecord.getMinBufferSize(
            48000, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT
        )
        if (minBuffer <= 0) return null
        val bufferSize = maxOf(minBuffer, 960 * 2 * 4)
        for (source in intArrayOf(
            MediaRecorder.AudioSource.VOICE_RECOGNITION,
            MediaRecorder.AudioSource.UNPROCESSED,
            MediaRecorder.AudioSource.MIC
        )) {
            val rec = try {
                AudioRecord(source, 48000, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, bufferSize)
            } catch (_: Throwable) {
                continue
            }
            if (rec.state == AudioRecord.STATE_INITIALIZED) return rec
            runCatching { rec.release() }
        }
        return null
    }

    private fun loop() {
        Process.setThreadPriority(Process.THREAD_PRIORITY_AUDIO)
        val encoder = try {
            OpusEncoder()
        } catch (t: Throwable) {
            onError("Opus encoder load failed: ${t.message}")
            running.set(false)
            return
        }
        if (!encoder.isValid) {
            onError("Opus encoder initialization failed")
            encoder.close()
            running.set(false)
            return
        }
        val rec = createRecord()
        if (rec == null) {
            onError("AudioRecord initialization failed")
            encoder.close()
            running.set(false)
            return
        }
        record = rec
        try {
            rec.startRecording()
            val frame = ShortArray(960)
            var filled = 0
            while (running.get()) {
                val read = rec.read(frame, filled, 960 - filled)
                if (read < 0) break
                if (read == 0) continue
                filled += read
                if (filled == 960) {
                    val packet = encoder.encode(frame, 960)
                    if (packet != null && packet.isNotEmpty()) onPacket(packet)
                    filled = 0
                }
            }
        } catch (t: Throwable) {
            if (running.get()) onError("Audio capture error: ${t.message}")
        } finally {
            running.set(false)
            runCatching { rec.stop() }
            runCatching { rec.release() }
            if (record === rec) record = null
            encoder.close()
        }
    }

    companion object {
        fun isSupported(): Boolean = true
    }
}
