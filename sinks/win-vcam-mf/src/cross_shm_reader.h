// Reader for the host's cross-session file-backed NV12 triple buffer
// (C:\ProgramData\phone-as-webcam\shm\<name>.current -> <name>.<id>.shm).
//
// Runs inside the FrameServer service (LocalService, session 0) or in an
// in-process test; not thread-safe by itself, callers serialize access.
#pragma once

#include <chrono>
#include <cstdint>
#include <string>
#include <vector>

#include <windows.h>

namespace vcam_mf {

inline constexpr uint32_t kShmMagic = 0x49524E46u;
inline constexpr uint32_t kShmVersion = 1u;
inline constexpr uint32_t kShmSlotCount = 3u;
inline constexpr uint32_t kShmHeaderSize = 64u;
inline constexpr uint32_t kShmMaxDimension = 8192u;

enum class CrossReadResult {
    NewFrame,
    NoNewFrame,
    Error,
};

class CrossShmReader {
public:
    CrossShmReader() = default;
    ~CrossShmReader();

    CrossShmReader(const CrossShmReader&) = delete;
    CrossShmReader& operator=(const CrossShmReader&) = delete;

    // Takes the exclusive reader lock <dir>\<name>.lock and tries to attach to
    // the current backing file. Returns false when the lock cannot be taken
    // (e.g. another reader is active) or the directory is unusable.
    bool Open(const std::wstring& dir, const std::wstring& name);

    // Releases the reader lock and all mapping/file handles.
    void Close();

    bool IsOpen() const { return lockFile_ != INVALID_HANDLE_VALUE; }
    bool IsAttached() const { return view_ != nullptr && !poisoned_; }
    bool IsPoisoned() const { return poisoned_; }
    uint32_t width() const { return width_; }
    uint32_t height() const { return height_; }
    const std::wstring& last_error() const { return lastError_; }

    // Copies the latest frame into `out` when newer than the previous call.
    CrossReadResult ReadLatest(std::vector<uint8_t>* out, uint32_t* width, uint32_t* height);

private:
    void CloseBacking();
    void RefreshPointer();
    void TryAttach(const std::wstring& candidate);
    bool ValidateHeader();

    std::wstring dir_;
    std::wstring name_;
    std::wstring currentFile_;
    std::wstring lastError_;

    HANDLE lockFile_ = INVALID_HANDLE_VALUE;
    HANDLE file_ = INVALID_HANDLE_VALUE;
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

    std::chrono::steady_clock::time_point nextPointerCheck_{};
};

}  // namespace vcam_mf
