// Clean-room reader for the phone-as-webcam triple-buffered NV12 shared-memory
// contract (crates/phone-as-webcam-sinks/src/shm.rs, shared_memory 0.12.x on
// Windows). The reader mirrors the Rust `ShmFrameReader`:
//   * opens the host's backing file %TEMP%\shared_memory-rs\<name> + mapping,
//   * takes the exclusive reader lock
//     %TEMP%\phone-as-webcam-sinks-locks\<name>.lock (LockFileEx, full range),
//   * validates magic/version/NV12 geometry/state,
//   * adopts `reader_slot` from the shared state word,
//   * swaps `(middle, reader)` via SeqCst CAS and copies a newer slot.
#pragma once

#include <atomic>
#include <cstdint>
#include <string>
#include <vector>

#include <windows.h>

namespace vcam {

inline constexpr wchar_t kDefaultShmName[] = L"phone_as_webcam_nv12_v1";
inline constexpr wchar_t kShmNameEnvVar[] = L"PHONE_AS_WEBCAM_SHM_NAME";

inline constexpr uint32_t kShmMagic = 0x49524E46u;
inline constexpr uint32_t kShmVersion = 1u;
inline constexpr uint32_t kShmSlotCount = 3u;
inline constexpr uint32_t kShmHeaderSize = 64u;
inline constexpr uint32_t kShmMaxDimension = 8192u;

// Same rules as `validate_shm_name` in shm.rs: 1-128 ASCII chars from
// [A-Za-z0-9_.-], no trailing '.', no Windows reserved device names.
bool IsValidShmName(const std::wstring& name);

// Reads PHONE_AS_WEBCAM_SHM_NAME from the environment; falls back to the
// default mapping name when unset or invalid.
std::wstring ShmNameFromEnvironment();

struct ShmFrameInfo {
    uint32_t seq = 0;
    uint32_t width = 0;
    uint32_t height = 0;
};

enum class ShmReadResult {
    NewFrame,    // a newer frame was copied into the caller's buffer
    NoNewFrame,  // no newer frame is currently published
    Error,       // corrupt header/state; the reader must be closed and reopened
};

// Not thread-safe; intended to be owned by the capture pin and used from its
// streaming thread (open/close serialized with the pin's stop/start logic).
class ShmReader {
public:
    ShmReader() = default;
    ~ShmReader();

    ShmReader(const ShmReader&) = delete;
    ShmReader& operator=(const ShmReader&) = delete;

    // Attempts to open the named mapping, take the reader lock and validate the
    // header. Returns false and leaves the reader closed on any failure.
    bool Open(const std::wstring& name);

    // Releases the reader lock and closes all handles. Safe to call repeatedly.
    void Close();

    bool IsOpen() const { return view_ != nullptr && !poisoned_; }
    bool IsPoisoned() const { return poisoned_; }

    uint32_t width() const { return width_; }
    uint32_t height() const { return height_; }
    uint32_t slot_size() const { return slotSize_; }
    const std::wstring& name() const { return name_; }
    const std::wstring& last_error() const { return lastError_; }

    // Performs the reader half of the triple-buffer protocol and, when a newer
    // frame exists, copies `slot_size` tightly packed NV12 bytes into `out`.
    ShmReadResult ReadLatest(std::vector<uint8_t>* out, ShmFrameInfo* info);

    // True while the backing file path still names the same file that was
    // opened. The host's Drop renames the backing file, so a mismatch means
    // the mapping we hold is stale and should be closed/reopened.
    bool IsBackingCurrent() const;

private:
    bool ValidateHeader();
    void ResetHandles();

    std::wstring name_;
    std::wstring mappingPath_;

    HANDLE lockFile_ = nullptr;
    HANDLE mapping_ = nullptr;
    uint8_t* view_ = nullptr;
    size_t viewSize_ = 0;

    uint32_t width_ = 0;
    uint32_t height_ = 0;
    uint32_t slotSize_ = 0;
    uint32_t slotStride_ = 0;
    uint32_t slotsOffset_ = 0;
    uint32_t readSlot_ = 0;
    uint32_t lastSeq_ = 0;
    bool poisoned_ = false;

    DWORD volumeSerial_ = 0;
    uint32_t fileIndexHigh_ = 0;
    uint32_t fileIndexLow_ = 0;

    std::wstring lastError_;
};

}  // namespace vcam
