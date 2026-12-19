// paw_pcm_ring.h - pure PCM ring reader logic for the virtual microphone SHM.
//
// No OS headers, no allocation, no exceptions. Shared by the kernel PCM source
// and by user-mode tests/tools. Callers must hold a view that has already been
// accepted by paw_audio::ValidateHeader and pass that call's write_frame.
//
// Reading policy (capture side):
//   - On bind / host restart the cursor starts at the current write_frame, so
//     old audio is never replayed and the first call outputs silence.
//   - If no new frames arrive for kStaleAfterMs, output silence and resync the
//     cursor to write_frame (so a restarted host does not replay stale samples).
//   - If the writer lapped the reader (available > capacity), skip ahead to the
//     newest `capacity` frames (drop oldest).
//   - Underrun is always zero-filled; dst[0..frames) is always fully written.
#pragma once

#include "paw_audio_shm.h"

namespace paw_audio {

struct RingCursor {
    uint64_t read_frame = 0;
    uint64_t last_write_frame = 0;
    uint64_t last_progress_ms = 0;
    uint32_t capacity_frames = 0;
    bool bound = false;
};

inline void RingUnbind(RingCursor* cursor) {
    if (cursor != nullptr) {
        *cursor = RingCursor{};
    }
}

inline void RingBind(RingCursor* cursor, uint32_t capacity_frames, uint64_t write_frame,
                     uint64_t now_ms) {
    if (cursor == nullptr) {
        return;
    }
    cursor->read_frame = write_frame;
    cursor->last_write_frame = write_frame;
    cursor->last_progress_ms = now_ms;
    cursor->capacity_frames = capacity_frames;
    cursor->bound = true;
}

inline int16_t LoadSampleLe(const volatile uint8_t* view, uint64_t byte_offset) {
    const uint16_t lo = view[byte_offset];
    const uint16_t hi = view[byte_offset + 1];
    return static_cast<int16_t>(static_cast<uint16_t>(lo | static_cast<uint16_t>(hi << 8)));
}

inline void StoreSampleLe(volatile uint8_t* view, uint64_t byte_offset, int16_t sample) {
    const uint16_t value = static_cast<uint16_t>(sample);
    view[byte_offset] = static_cast<uint8_t>(value & 0xFFu);
    view[byte_offset + 1] = static_cast<uint8_t>((value >> 8) & 0xFFu);
}

inline void FillSilence(int16_t* dst, uint32_t frames) {
    if (dst == nullptr) {
        return;
    }
    for (uint32_t i = 0; i < frames; ++i) {
        dst[i] = 0;
    }
}

// Fills dst[0..frames) with mono i16 PCM from the ring (or silence).
// `view` must be the same validated mapping whose write_frame is `write_frame`
// and whose size is at least RequiredViewSize(cursor->capacity_frames).
// Returns the number of non-silent frames copied (0 when output is all silence).
inline uint32_t RingRead(RingCursor* cursor, const volatile uint8_t* view, uint64_t write_frame,
                         uint64_t now_ms, int16_t* dst, uint32_t frames) {
    if (dst == nullptr || frames == 0) {
        return 0;
    }
    FillSilence(dst, frames);
    if (cursor == nullptr || !cursor->bound || view == nullptr || cursor->capacity_frames == 0) {
        return 0;
    }

    const uint32_t capacity = cursor->capacity_frames;

    // Host restarted (fresh backing starts write_frame at 0) or cursor is
    // ahead: resync without replaying anything.
    if (write_frame < cursor->read_frame) {
        cursor->read_frame = write_frame;
        cursor->last_write_frame = write_frame;
        cursor->last_progress_ms = now_ms;
        return 0;
    }

    // No observed progress for kStaleAfterMs: the host stopped publishing or
    // the capture stream was paused. Emit silence and resync to the newest
    // write_frame so a stopped/resumed host never replays old ring contents
    // (at most one ~poll-interval packet written right at the boundary is
    // discarded instead of being played late).
    if (now_ms > cursor->last_progress_ms &&
        (now_ms - cursor->last_progress_ms) >= kStaleAfterMs) {
        cursor->read_frame = write_frame;
        cursor->last_write_frame = write_frame;
        cursor->last_progress_ms = now_ms;
        return 0;
    }
    if (write_frame != cursor->last_write_frame) {
        cursor->last_write_frame = write_frame;
        cursor->last_progress_ms = now_ms;
    }

    uint64_t available = write_frame - cursor->read_frame;
    if (available > capacity) {
        // Writer lapped us: drop the oldest frames.
        cursor->read_frame = write_frame - capacity;
        available = capacity;
    }
    uint32_t toCopy = frames;
    if (static_cast<uint64_t>(toCopy) > available) {
        toCopy = static_cast<uint32_t>(available);
    }
    if (toCopy == 0) {
        return 0;
    }

    // `view` has room for capacity frames; modulo keeps every access inside the
    // validated ring even if a hostile writer advances write_frame wildly.
    uint32_t ringIndex = static_cast<uint32_t>(cursor->read_frame % capacity);
    for (uint32_t i = 0; i < toCopy; ++i) {
        const uint64_t offset =
            static_cast<uint64_t>(kDataOffset) + static_cast<uint64_t>(ringIndex) * kBytesPerFrame;
        dst[i] = LoadSampleLe(view, offset);
        ++ringIndex;
        if (ringIndex == capacity) {
            ringIndex = 0;
        }
    }
    cursor->read_frame += toCopy;
    return toCopy;
}

}  // namespace paw_audio
