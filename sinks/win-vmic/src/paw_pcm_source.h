// paw_pcm_source.h - kernel-mode read-only PCM source for the virtual
// microphone.
//
// Maps the publisher's cross-session backing file (see paw_audio_shm.h) and
// fills capture buffers with PCM, or with silence whenever the pointer file or
// backing file is missing, inactive, malformed or stale. It never allocates
// dynamically and never blocks on the host's I/O: every file/section call is
// made at PASSIVE_LEVEL from the stream's worker thread (or driver teardown).
// Mapped-view reads are guarded with SEH so a hostile truncation of the shared
// backing file results in silence instead of a bugcheck.
//
// Concurrency contract: PawPcmSource is NOT thread-safe. The miniport permits
// only one capture stream at a time (see PawWaveRtMiniport::NewStream), and its
// worker thread is the only caller of ReadFrames(); teardown joins that thread
// before Reset()/destruction.
//
// WDK NOTE: the Zw*/section mapping code below follows the public Nt/Zw
// documentation and must be compiled and reviewed against the WDK headers on a
// machine with the WDK installed. See the TODO(WDK) markers.
#pragma once

#include <ntddk.h>

#include "paw_audio_shm.h"
#include "paw_pcm_ring.h"

class PawPcmSource {
public:
    PawPcmSource() = default;
    ~PawPcmSource();

    PawPcmSource(const PawPcmSource&) = delete;
    PawPcmSource& operator=(const PawPcmSource&) = delete;

    // PASSIVE_LEVEL only. Releases any attachment and resets the poll timer.
    void Reset();

    // PASSIVE_LEVEL only. Always writes dst[0..frames) (mono i16 LE): PCM from
    // the host when live, otherwise silence. `frames` is bounded by the caller
    // (the WaveRT cyclic buffer, at most kMaxRingCapacityFrames per call).
    void ReadFrames(int16_t* dst, uint32_t frames);

    // For diagnostics/logging only; call from the owning worker thread.
    bool IsAttached() const { return view_ != nullptr; }

private:
    void CloseBacking();
    void CloseBackingRaw();
    void ReadFramesGuarded(int16_t* dst, uint32_t frames);
    bool ReadPointerName(char* outName, size_t outCapacity, size_t* outLength);
    bool TryAttach(const char* backingName, size_t backingLength, uint64_t nowMs);
    void Refresh(uint64_t nowMs);

    HANDLE file_ = nullptr;
    HANDLE section_ = nullptr;
    void* view_ = nullptr;
    SIZE_T viewSize_ = 0;
    char backingName_[128] = {};
    size_t backingLength_ = 0;
    uint64_t nextPollMs_ = 0;
    paw_audio::RingCursor cursor_{};
};
