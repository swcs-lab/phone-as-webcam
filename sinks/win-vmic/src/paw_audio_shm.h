// paw_audio_shm.h - clean-room cross-session PCM shared-memory contract (v1).
//
// This header is the single source of truth for the phone-as-webcam virtual
// microphone PCM ring. It is shared by:
//   - the kernel-mode WaveRT capture driver (sinks/win-vmic/src/paw_pcm_source.*)
//   - the user-mode synthetic test producer (sinks/win-vmic/tools)
//   - the Rust host publisher in crates/phone-as-webcam-sinks (audio_shm.rs)
//
// It has no OS headers and no allocation. It is written for MSVC x64 (user or
// kernel mode) and falls back to GCC/Clang __atomic builtins elsewhere.
//
// ---------------------------------------------------------------------------
// Directory and pointer file
// ---------------------------------------------------------------------------
//   Default directory (driver, fixed):  C:\ProgramData\phone-as-webcam\audio
//   Kernel path prefix:                 \??\C:\ProgramData\phone-as-webcam\audio
//   Pointer file:                       <dir>\phone_as_webcam_pcm_v1.current
//   Pointer content:                    ASCII backing file name + "\n"
//   Backing file name:                  phone_as_webcam_pcm_v1.<pid>.<hex>.<n>.shm
//
// The pointer file is published atomically by renaming a temp file over it, so
// a reader only ever sees a complete name. The directory is created with an
// explicit ACL by install.ps1. The kernel driver always uses the fixed
// ProgramData path; the PHONE_AS_WEBCAM_AUDIO_SHM_DIR environment override is
// honoured by user-mode tools only (the kernel has no per-user environment).
//
// A publisher creates a fresh backing file per run (never resizes a mapped
// file) and republishes the pointer, so a restarted publisher is picked up by
// the reader's pointer poll (every 250 ms) without racing an old mapping.
//
// ---------------------------------------------------------------------------
// Backing file layout (little-endian, x64)
// ---------------------------------------------------------------------------
//   total size = 64 + ring_capacity_frames * 2 bytes (mono i16 LE)
//
//   offset  size  field
//   0       4     magic                    0x41574150 ("PAWA" little-endian)
//   4       4     version                  1
//   8       4     sample_rate              48000 (fixed)
//   12      4     channels                 1 (fixed; stereo is produced by
//                                            duplicating the mono sample)
//   16      4     ring_capacity_frames     u32, 1024..1440000 (30 s max)
//   20      4     header_size              64
//   24      4     data_offset              64
//   28      4     state                    0 = inactive, 1 = active
//   32      8     write_frame              u64, monotonic total frames written
//   40      24    reserved                must be zero; ignored by readers
//   64      ...   PCM ring                i16 LE samples, one per frame;
//                                            frame k lives at
//                                            data_offset + (k % capacity) * 2
//
// ---------------------------------------------------------------------------
// Ordering (single writer, single kernel reader; x64 TSO)
// ---------------------------------------------------------------------------
//   Writer, for each block of N frames:
//     1. write the N i16 samples into the ring slots for
//        [write_frame, write_frame + N) with ordinary stores;
//     2. StoreU64Release(write_frame, write_frame + N).
//   Reader:
//     1. w = LoadU64Acquire(write_frame);
//     2. read samples only for frames < w.
//   The producer must never let unread distance exceed capacity for long; the
//   reader drops the oldest frames when w - read_frame > capacity. Mono frames
//   are 16-bit samples, so "frame" and "sample" are interchangeable here.
//
//   state is written only when the stream starts (active) and stops
//   (inactive). A reader that sees state == inactive (or a missing/invalid
//   pointer/backing file) outputs silence.
#pragma once

#include <cstddef>
#include <cstdint>

#if defined(_MSC_VER)
#include <intrin.h>
#endif

namespace paw_audio {

inline constexpr uint32_t kShmMagic = 0x41574150u;  // "PAWA" little-endian
inline constexpr uint32_t kShmVersion = 1u;

inline constexpr uint32_t kSampleRate = 48000u;
inline constexpr uint32_t kChannels = 1u;
inline constexpr uint32_t kBitsPerSample = 16u;
inline constexpr uint32_t kBytesPerSample = kBitsPerSample / 8u;
inline constexpr uint32_t kBytesPerFrame = kChannels * kBytesPerSample;  // 2

inline constexpr uint32_t kHeaderSize = 64u;
inline constexpr uint32_t kDataOffset = 64u;

inline constexpr uint32_t kDefaultRingCapacityFrames = 48000u;  // 1 s
inline constexpr uint32_t kMinRingCapacityFrames = 1024u;
inline constexpr uint32_t kMaxRingCapacityFrames = 48000u * 30u;  // 30 s hard bound

inline constexpr uint32_t kStateInactive = 0u;
inline constexpr uint32_t kStateActive = 1u;

inline constexpr size_t kOffMagic = 0;
inline constexpr size_t kOffVersion = 4;
inline constexpr size_t kOffSampleRate = 8;
inline constexpr size_t kOffChannels = 12;
inline constexpr size_t kOffRingCapacityFrames = 16;
inline constexpr size_t kOffHeaderSize = 20;
inline constexpr size_t kOffDataOffset = 24;
inline constexpr size_t kOffState = 28;
inline constexpr size_t kOffWriteFrame = 32;
inline constexpr size_t kOffReserved = 40;
inline constexpr size_t kReservedBytes = 24;

static_assert(kOffWriteFrame % 8 == 0, "write_frame must be 8-byte aligned");
static_assert(kOffWriteFrame + 8 + kReservedBytes == kHeaderSize, "header layout");
static_assert(kDataOffset == kHeaderSize, "PCM ring starts right after the header");

// Largest backing file accepted by readers: 64 + 1,440,000 * 2 = 2,880,064 bytes.
inline constexpr uint64_t kMaxBackingFileBytes =
    static_cast<uint64_t>(kDataOffset) +
    static_cast<uint64_t>(kMaxRingCapacityFrames) * kBytesPerFrame;

inline constexpr char kShmDirDefault[] = "C:\\ProgramData\\phone-as-webcam\\audio";
inline constexpr wchar_t kShmDirKernel[] = L"\\??\\C:\\ProgramData\\phone-as-webcam\\audio";
inline constexpr char kShmName[] = "phone_as_webcam_pcm_v1";
inline constexpr size_t kShmNameLength = sizeof(kShmName) - 1;  // 22
inline constexpr char kShmDirEnv[] = "PHONE_AS_WEBCAM_AUDIO_SHM_DIR";

// Poll interval for the pointer file when the current backing is missing or
// stale, and after which a non-advancing write_frame is treated as host stop.
inline constexpr uint64_t kPointerPollIntervalMs = 250u;
inline constexpr uint64_t kStaleAfterMs = 300u;
inline constexpr uint32_t kPollIntervalMs = 10u;  // driver worker wake period

// ---------------------------------------------------------------------------
// Little-endian atomic loads/stores. x64 has acquire/release for plain aligned
// loads/stores; the compiler barrier stops MSVC from reordering the PCM copy
// across the write_frame load/store. On non-x64 or weakly ordered targets this
// would need real fences (the driver and tools are x64-only).
// ---------------------------------------------------------------------------

#if defined(_MSC_VER)

inline void CompilerBarrier() { _ReadWriteBarrier(); }

inline uint32_t LoadU32Relaxed(const volatile uint8_t* base, size_t offset) {
    return static_cast<uint32_t>(
        __iso_volatile_load32(reinterpret_cast<const volatile int*>(base + offset)));
}

inline void StoreU32Relaxed(volatile uint8_t* base, size_t offset, uint32_t value) {
    __iso_volatile_store32(reinterpret_cast<volatile int*>(base + offset),
                           static_cast<int>(value));
}

inline uint32_t LoadU32Acquire(const volatile uint8_t* base, size_t offset) {
    const uint32_t value = LoadU32Relaxed(base, offset);
    CompilerBarrier();
    return value;
}

inline uint64_t LoadU64Acquire(const volatile uint8_t* base, size_t offset) {
    const uint64_t value = static_cast<uint64_t>(
        __iso_volatile_load64(reinterpret_cast<const volatile __int64*>(base + offset)));
    CompilerBarrier();
    return value;
}

inline void StoreU32Release(volatile uint8_t* base, size_t offset, uint32_t value) {
    CompilerBarrier();
    StoreU32Relaxed(base, offset, value);
}

inline void StoreU64Release(volatile uint8_t* base, size_t offset, uint64_t value) {
    CompilerBarrier();
    __iso_volatile_store64(reinterpret_cast<volatile __int64*>(base + offset),
                           static_cast<__int64>(value));
}

#else

inline void CompilerBarrier() { __atomic_signal_fence(__ATOMIC_SEQ_CST); }

inline uint32_t LoadU32Relaxed(const volatile uint8_t* base, size_t offset) {
    return __atomic_load_n(reinterpret_cast<const uint32_t*>(const_cast<const uint8_t*>(base) + offset),
                           __ATOMIC_RELAXED);
}

inline void StoreU32Relaxed(volatile uint8_t* base, size_t offset, uint32_t value) {
    __atomic_store_n(reinterpret_cast<uint32_t*>(const_cast<uint8_t*>(base) + offset), value,
                     __ATOMIC_RELAXED);
}

inline uint32_t LoadU32Acquire(const volatile uint8_t* base, size_t offset) {
    return __atomic_load_n(reinterpret_cast<const uint32_t*>(const_cast<const uint8_t*>(base) + offset),
                           __ATOMIC_ACQUIRE);
}

inline uint64_t LoadU64Acquire(const volatile uint8_t* base, size_t offset) {
    return __atomic_load_n(reinterpret_cast<const uint64_t*>(const_cast<const uint8_t*>(base) + offset),
                           __ATOMIC_ACQUIRE);
}

inline void StoreU32Release(volatile uint8_t* base, size_t offset, uint32_t value) {
    __atomic_store_n(reinterpret_cast<uint32_t*>(const_cast<uint8_t*>(base) + offset), value,
                     __ATOMIC_RELEASE);
}

inline void StoreU64Release(volatile uint8_t* base, size_t offset, uint64_t value) {
    __atomic_store_n(reinterpret_cast<uint64_t*>(const_cast<uint8_t*>(base) + offset), value,
                     __ATOMIC_RELEASE);
}

#endif

// ---------------------------------------------------------------------------
// Name validation (strict; no path separators, no traversal, no drive letters)
// ---------------------------------------------------------------------------

inline bool IsAsciiAlnum(char ch) {
    return (ch >= '0' && ch <= '9') || (ch >= 'A' && ch <= 'Z') || (ch >= 'a' && ch <= 'z');
}

inline bool IsAsciiDigit(char ch) { return ch >= '0' && ch <= '9'; }

inline bool IsAsciiHex(char ch) {
    return IsAsciiDigit(ch) || (ch >= 'A' && ch <= 'F') || (ch >= 'a' && ch <= 'f');
}

// Base mapping name: 1..96 chars of [A-Za-z0-9_-]. Dots are rejected so a name
// can never combine with the directory/pointer suffixes into a traversal.
inline bool ValidateShmName(const char* name, size_t length) {
    if (name == nullptr || length == 0 || length > 96) {
        return false;
    }
    for (size_t i = 0; i < length; ++i) {
        const char ch = name[i];
        if (!IsAsciiAlnum(ch) && ch != '_' && ch != '-') {
            return false;
        }
    }
    return true;
}

// Backing file name as generated by the publisher:
//   <kShmName>.<digits 1..10>.<hex 1..16>.<digits 1..10>.shm
// Total length is capped at 127 chars. This rejects every path separator,
// "..", drive letter, colon, whitespace and non-ASCII byte by construction.
inline bool ValidateBackingName(const char* candidate, size_t length) {
    if (candidate == nullptr || length == 0 || length > 127) {
        return false;
    }
    const size_t prefixLen = kShmNameLength + 1;  // "phone_as_webcam_pcm_v1."
    if (length <= prefixLen + 4) {
        return false;
    }
    for (size_t i = 0; i < kShmNameLength; ++i) {
        if (candidate[i] != kShmName[i]) {
            return false;
        }
    }
    if (candidate[kShmNameLength] != '.') {
        return false;
    }
    if (candidate[length - 4] != '.' || candidate[length - 3] != 's' ||
        candidate[length - 2] != 'h' || candidate[length - 1] != 'm') {
        return false;
    }

    const size_t stemBegin = prefixLen;
    const size_t stemEnd = length - 4;  // exclusive
    size_t partStart = stemBegin;
    size_t partIndex = 0;
    for (size_t i = stemBegin; i <= stemEnd; ++i) {
        if (i == stemEnd || candidate[i] == '.') {
            const size_t partLen = i - partStart;
            if (partLen == 0) {
                return false;
            }
            if (partIndex == 0 || partIndex == 2) {
                if (partLen > 10) {
                    return false;
                }
                for (size_t j = partStart; j < i; ++j) {
                    if (!IsAsciiDigit(candidate[j])) {
                        return false;
                    }
                }
            } else if (partIndex == 1) {
                if (partLen > 16) {
                    return false;
                }
                for (size_t j = partStart; j < i; ++j) {
                    if (!IsAsciiHex(candidate[j])) {
                        return false;
                    }
                }
            } else {
                return false;  // more than three dot-separated parts
            }
            ++partIndex;
            partStart = i + 1;
        }
    }
    return partIndex == 3;
}

// ---------------------------------------------------------------------------
// Header read/write helpers
// ---------------------------------------------------------------------------

struct HeaderInfo {
    uint32_t sample_rate = 0;
    uint32_t channels = 0;
    uint32_t ring_capacity_frames = 0;
    uint32_t state = kStateInactive;
    uint64_t write_frame = 0;
};

inline uint64_t RequiredViewSize(uint32_t ring_capacity_frames) {
    return static_cast<uint64_t>(kDataOffset) +
           static_cast<uint64_t>(ring_capacity_frames) * kBytesPerFrame;
}

// Writes the v1 header into a zeroed view. The view must be at least
// RequiredViewSize(capacity) bytes. Ends with state = active.
inline void InitializeHeader(volatile uint8_t* view, uint32_t capacity_frames) {
    StoreU32Relaxed(view, kOffState, kStateInactive);
    StoreU64Release(view, kOffWriteFrame, 0);
    for (size_t i = 0; i < kReservedBytes; ++i) {
        view[kOffReserved + i] = 0;
    }
    StoreU32Relaxed(view, kOffMagic, kShmMagic);
    StoreU32Relaxed(view, kOffVersion, kShmVersion);
    StoreU32Relaxed(view, kOffSampleRate, kSampleRate);
    StoreU32Relaxed(view, kOffChannels, kChannels);
    StoreU32Relaxed(view, kOffRingCapacityFrames, capacity_frames);
    StoreU32Relaxed(view, kOffHeaderSize, kHeaderSize);
    StoreU32Relaxed(view, kOffDataOffset, kDataOffset);
    // Release store: all header fields above are visible before state=active.
    StoreU32Release(view, kOffState, kStateActive);
}

// Validates a mapped backing view. Returns false for any bad magic, version,
// format, capacity, state or a view that is shorter than the declared ring.
// Never reads outside [view, view + view_size).
inline bool ValidateHeader(const volatile uint8_t* view, size_t view_size, HeaderInfo* out) {
    if (view == nullptr || out == nullptr || view_size < kHeaderSize) {
        return false;
    }
    if (LoadU32Relaxed(view, kOffMagic) != kShmMagic) {
        return false;
    }
    if (LoadU32Relaxed(view, kOffVersion) != kShmVersion) {
        return false;
    }
    if (LoadU32Relaxed(view, kOffSampleRate) != kSampleRate) {
        return false;
    }
    if (LoadU32Relaxed(view, kOffChannels) != kChannels) {
        return false;
    }
    if (LoadU32Relaxed(view, kOffHeaderSize) != kHeaderSize ||
        LoadU32Relaxed(view, kOffDataOffset) != kDataOffset) {
        return false;
    }
    const uint32_t capacity = LoadU32Relaxed(view, kOffRingCapacityFrames);
    if (capacity < kMinRingCapacityFrames || capacity > kMaxRingCapacityFrames) {
        return false;
    }
    if (RequiredViewSize(capacity) > static_cast<uint64_t>(view_size)) {
        return false;
    }
    const uint32_t state = LoadU32Acquire(view, kOffState);
    if (state != kStateInactive && state != kStateActive) {
        return false;
    }
    out->sample_rate = kSampleRate;
    out->channels = kChannels;
    out->ring_capacity_frames = capacity;
    out->state = state;
    out->write_frame = LoadU64Acquire(view, kOffWriteFrame);
    return true;
}

}  // namespace paw_audio
