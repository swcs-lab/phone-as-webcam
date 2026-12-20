// JNI wrapper around libopus for the phone-as-webcam Android sender.
// 48 kHz mono 20 ms (960 sample) Opus packets.
#include <jni.h>
#include <opus.h>

#include <mutex>
#include <new>
#include <vector>

namespace {

struct EncoderHandle {
    OpusEncoder* encoder = nullptr;
    std::mutex mutex;
};

}  // namespace

extern "C" JNIEXPORT jlong JNICALL
Java_id_web_studyworkchillsleep_phoneaswebcam_OpusEncoder_nativeCreate(JNIEnv*, jobject) {
    int error = OPUS_OK;
    OpusEncoder* encoder = opus_encoder_create(48000, 1, OPUS_APPLICATION_AUDIO, &error);
    if (error != OPUS_OK || encoder == nullptr) {
        return 0;
    }
    opus_encoder_ctl(encoder, OPUS_SET_BITRATE(64000));
    opus_encoder_ctl(encoder, OPUS_SET_COMPLEXITY(5));
    opus_encoder_ctl(encoder, OPUS_SET_VBR(1));
    opus_encoder_ctl(encoder, OPUS_SET_SIGNAL(OPUS_SIGNAL_VOICE));
    auto* handle = new (std::nothrow) EncoderHandle();
    if (handle == nullptr) {
        opus_encoder_destroy(encoder);
        return 0;
    }
    handle->encoder = encoder;
    return reinterpret_cast<jlong>(handle);
}

extern "C" JNIEXPORT jint JNICALL
Java_id_web_studyworkchillsleep_phoneaswebcam_OpusEncoder_nativeEncode(JNIEnv* env, jobject, jlong handle, jshortArray pcm,
                                                       jint samples, jbyteArray out) {
    if (handle == 0 || pcm == nullptr || out == nullptr || samples <= 0) {
        return -1;
    }
    auto* h = reinterpret_cast<EncoderHandle*>(handle);
    if (env->GetArrayLength(pcm) < samples) {
        return -2;
    }
    const int outCapacity = env->GetArrayLength(out);
    if (outCapacity <= 0) {
        return -3;
    }
    std::vector<opus_int16> input(static_cast<size_t>(samples));
    env->GetShortArrayRegion(pcm, 0, samples, input.data());
    std::vector<unsigned char> packet(static_cast<size_t>(outCapacity));
    int encoded = 0;
    {
        std::lock_guard<std::mutex> lock(h->mutex);
        if (h->encoder == nullptr) {
            return -4;
        }
        encoded = opus_encode(h->encoder, input.data(), samples, packet.data(), outCapacity);
    }
    if (encoded < 0) {
        return encoded;
    }
    env->SetByteArrayRegion(out, 0, encoded, reinterpret_cast<const jbyte*>(packet.data()));
    return encoded;
}

extern "C" JNIEXPORT void JNICALL
Java_id_web_studyworkchillsleep_phoneaswebcam_OpusEncoder_nativeDestroy(JNIEnv*, jobject, jlong handle) {
    if (handle == 0) {
        return;
    }
    auto* h = reinterpret_cast<EncoderHandle*>(handle);
    {
        std::lock_guard<std::mutex> lock(h->mutex);
        if (h->encoder != nullptr) {
            opus_encoder_destroy(h->encoder);
            h->encoder = nullptr;
        }
    }
    delete h;
}
