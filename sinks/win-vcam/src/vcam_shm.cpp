#include "vcam_shm.h"

#include <cstdio>
#include <cstring>
#include <string>

namespace vcam {

namespace {

constexpr size_t kOffMagic = 0;
constexpr size_t kOffVersion = 4;
constexpr size_t kOffWidth = 8;
constexpr size_t kOffHeight = 12;
constexpr size_t kOffPixelFormat = 16;
constexpr size_t kOffSlotCount = 20;
constexpr size_t kOffSlotSize = 24;
constexpr size_t kOffSlotStride = 28;
constexpr size_t kOffSlotsOffset = 32;
constexpr size_t kOffState = 40;
constexpr size_t kOffSlotSeqBase = 48;
constexpr uint32_t kPixelFormatNv12 = 0;

static_assert(std::atomic_ref<uint32_t>::is_always_lock_free,
              "lock-free 32-bit atomics are required for the SHM header");

// All header fields are 4-byte aligned and the mapping base is page aligned.
uint32_t LoadRelaxed(const uint8_t* base, size_t offset) {
    std::atomic_ref<uint32_t> word(*reinterpret_cast<uint32_t*>(const_cast<uint8_t*>(base) + offset));
    return word.load(std::memory_order_relaxed);
}

uint32_t LoadAcquire(const uint8_t* base, size_t offset) {
    std::atomic_ref<uint32_t> word(*reinterpret_cast<uint32_t*>(const_cast<uint8_t*>(base) + offset));
    return word.load(std::memory_order_acquire);
}

constexpr bool ValidState(uint32_t state) {
    if ((state & ~0xFu) != 0) {
        return false;
    }
    const uint32_t middle = (state >> 2) & 0x3u;
    const uint32_t reader = state & 0x3u;
    return middle < kShmSlotCount && reader < kShmSlotCount && middle != reader;
}

bool SeqIsNewer(uint32_t seq, uint32_t last) {
    if (seq == 0) {
        return false;
    }
    if (last == 0) {
        return true;
    }
    const uint32_t diff = seq - last;
    return diff != 0 && diff < 0x80000000u;
}

bool IsWindowsReservedName(const std::wstring& name) {
    size_t dot = name.find(L'.');
    std::wstring base = (dot == std::wstring::npos) ? name : name.substr(0, dot);
    for (wchar_t& ch : base) {
        if (ch >= L'a' && ch <= L'z') {
            ch = static_cast<wchar_t>(ch - L'a' + L'A');
        }
    }
    if (base == L"CON" || base == L"PRN" || base == L"AUX" || base == L"NUL") {
        return true;
    }
    if (base.size() == 4 && (base.compare(0, 3, L"COM") == 0 || base.compare(0, 3, L"LPT") == 0)) {
        return base[3] >= L'1' && base[3] <= L'9';
    }
    return false;
}

std::wstring GetTempDirectory() {
    std::wstring buffer(32768, L'\0');
    const DWORD length = GetTempPathW(static_cast<DWORD>(buffer.size()), buffer.data());
    if (length == 0 || length >= buffer.size()) {
        return std::wstring();
    }
    buffer.resize(length);
    return buffer;
}

std::wstring JoinPath(const std::wstring& dir, const std::wstring& leaf) {
    if (dir.empty() || dir.back() == L'\\' || dir.back() == L'/') {
        return dir + leaf;
    }
    return dir + L"\\" + leaf;
}

std::wstring FormatError(const wchar_t* what, DWORD code) {
    wchar_t buf[64] = {};
    swprintf_s(buf, L" (win32=%lu)", code);
    return std::wstring(what) + buf;
}

}  // namespace

bool IsValidShmName(const std::wstring& name) {
    if (name.empty() || name.size() > 128 || name.back() == L'.' || IsWindowsReservedName(name)) {
        return false;
    }
    for (const wchar_t ch : name) {
        const bool ok = (ch >= L'0' && ch <= L'9') || (ch >= L'A' && ch <= L'Z') ||
                        (ch >= L'a' && ch <= L'z') || ch == L'_' || ch == L'-' || ch == L'.';
        if (!ok) {
            return false;
        }
    }
    return true;
}

std::wstring ShmNameFromEnvironment() {
    wchar_t buffer[256] = {};
    const DWORD length = GetEnvironmentVariableW(kShmNameEnvVar, buffer, static_cast<DWORD>(std::size(buffer)));
    if (length > 0 && length < std::size(buffer)) {
        std::wstring candidate(buffer, length);
        if (IsValidShmName(candidate)) {
            return candidate;
        }
    }
    return kDefaultShmName;
}

ShmReader::~ShmReader() {
    Close();
}

void ShmReader::ResetHandles() {
    if (view_ != nullptr) {
        UnmapViewOfFile(view_);
        view_ = nullptr;
    }
    if (mapping_ != nullptr) {
        CloseHandle(mapping_);
        mapping_ = nullptr;
    }
    if (lockFile_ != nullptr) {
        // Closing the handle releases the LockFileEx range; unlock explicitly
        // first to mirror the Rust reader's Drop.
        OVERLAPPED overlapped = {};
        UnlockFileEx(lockFile_, 0, 0xFFFFFFFFu, 0xFFFFFFFFu, &overlapped);
        CloseHandle(lockFile_);
        lockFile_ = nullptr;
    }
    viewSize_ = 0;
    width_ = 0;
    height_ = 0;
    slotSize_ = 0;
    slotStride_ = 0;
    slotsOffset_ = 0;
    readSlot_ = 0;
    lastSeq_ = 0;
    poisoned_ = false;
    volumeSerial_ = 0;
    fileIndexHigh_ = 0;
    fileIndexLow_ = 0;
}

void ShmReader::Close() {
    ResetHandles();
}

bool ShmReader::Open(const std::wstring& name) {
    Close();
    lastError_.clear();
    name_ = name;

    if (!IsValidShmName(name)) {
        lastError_ = L"invalid shared-memory name";
        return false;
    }
    const std::wstring temp = GetTempDirectory();
    if (temp.empty()) {
        lastError_ = L"cannot resolve the temporary directory";
        return false;
    }
    mappingPath_ = JoinPath(JoinPath(temp, L"shared_memory-rs"), name);

    // 1. Open the backing file first (mirrors shared_memory's open path and
    //    gives us a file identity to detect host restarts).
    HANDLE file = CreateFileW(mappingPath_.c_str(), GENERIC_READ | GENERIC_WRITE,
                              FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
                              FILE_ATTRIBUTE_TEMPORARY, nullptr);
    if (file == INVALID_HANDLE_VALUE) {
        lastError_ = FormatError(L"backing file not available", GetLastError());
        return false;
    }
    BY_HANDLE_FILE_INFORMATION fileInfo = {};
    const BOOL haveFileInfo = GetFileInformationByHandle(file, &fileInfo);
    const DWORD fileInfoError = haveFileInfo ? ERROR_SUCCESS : GetLastError();
    CloseHandle(file);
    if (!haveFileInfo) {
        lastError_ = FormatError(L"GetFileInformationByHandle failed", fileInfoError);
        return false;
    }

    // 2. Open the named mapping created by the host. Using OpenFileMappingW
    //    (not CreateFileMappingW) guarantees we never create a mapping when
    //    the host is absent or left a stale backing file.
    HANDLE map = OpenFileMappingW(FILE_MAP_READ | FILE_MAP_WRITE, FALSE, name.c_str());
    if (map == nullptr) {
        lastError_ = FormatError(L"named mapping not available", GetLastError());
        return false;
    }
    void* view = MapViewOfFile(map, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, 0);
    if (view == nullptr) {
        lastError_ = FormatError(L"MapViewOfFile failed", GetLastError());
        CloseHandle(map);
        return false;
    }
    MEMORY_BASIC_INFORMATION mbi = {};
    if (VirtualQuery(view, &mbi, sizeof(mbi)) == 0) {
        lastError_ = FormatError(L"VirtualQuery failed", GetLastError());
        UnmapViewOfFile(view);
        CloseHandle(map);
        return false;
    }

    mapping_ = map;
    view_ = static_cast<uint8_t*>(view);
    viewSize_ = mbi.RegionSize;
    volumeSerial_ = fileInfo.dwVolumeSerialNumber;
    fileIndexHigh_ = fileInfo.nFileIndexHigh;
    fileIndexLow_ = fileInfo.nFileIndexLow;

    // 3. Take the single-reader lock only after the mapping was found, so a
    //    missing mapping never leaves an orphan lock file (same as Rust).
    const std::wstring lockDir = JoinPath(temp, L"phone-as-webcam-sinks-locks");
    if (!CreateDirectoryW(lockDir.c_str(), nullptr) && GetLastError() != ERROR_ALREADY_EXISTS) {
        lastError_ = FormatError(L"cannot create reader lock directory", GetLastError());
        Close();
        return false;
    }
    const std::wstring lockPath = JoinPath(lockDir, name + L".lock");
    HANDLE lock = CreateFileW(lockPath.c_str(), GENERIC_READ | GENERIC_WRITE,
                              FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_ALWAYS,
                              FILE_ATTRIBUTE_NORMAL, nullptr);
    if (lock == INVALID_HANDLE_VALUE) {
        lastError_ = FormatError(L"cannot open reader lock file", GetLastError());
        Close();
        return false;
    }
    OVERLAPPED overlapped = {};
    if (!LockFileEx(lock, LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, 0xFFFFFFFFu, 0xFFFFFFFFu,
                    &overlapped)) {
        lastError_ = FormatError(L"reader lock is held by another reader", GetLastError());
        CloseHandle(lock);
        Close();
        return false;
    }
    lockFile_ = lock;

    // 4. Validate magic/version/geometry/state and adopt reader_slot.
    if (!ValidateHeader()) {
        Close();
        return false;
    }
    return true;
}

bool ShmReader::ValidateHeader() {
    if (view_ == nullptr || viewSize_ < kShmHeaderSize) {
        lastError_ = L"mapping is smaller than the 64-byte header";
        return false;
    }
    const uint32_t magic = LoadAcquire(view_, kOffMagic);
    if (magic != kShmMagic) {
        wchar_t buf[96] = {};
        swprintf_s(buf, L"invalid shared-memory magic 0x%08X", magic);
        lastError_ = buf;
        return false;
    }
    const uint32_t version = LoadRelaxed(view_, kOffVersion);
    if (version != kShmVersion) {
        lastError_ = L"unsupported shared-memory version";
        return false;
    }
    const uint32_t width = LoadRelaxed(view_, kOffWidth);
    const uint32_t height = LoadRelaxed(view_, kOffHeight);
    if (width == 0 || height == 0 || (width & 1u) != 0 || (height & 1u) != 0 || width > kShmMaxDimension ||
        height > kShmMaxDimension) {
        lastError_ = L"invalid NV12 dimensions in header";
        return false;
    }
    if (LoadRelaxed(view_, kOffPixelFormat) != kPixelFormatNv12) {
        lastError_ = L"unsupported pixel format in header";
        return false;
    }
    if (LoadRelaxed(view_, kOffSlotCount) != kShmSlotCount) {
        lastError_ = L"unsupported slot count in header";
        return false;
    }
    const uint64_t pixels = static_cast<uint64_t>(width) * static_cast<uint64_t>(height);
    const uint64_t slotSize64 = pixels + pixels / 2;
    const uint64_t stride64 = (slotSize64 + 63u) & ~uint64_t(63u);
    if (slotSize64 > 0xFFFFFFFFu || stride64 > 0xFFFFFFFFu) {
        lastError_ = L"frame geometry overflows the header layout";
        return false;
    }
    const uint32_t slotSize = static_cast<uint32_t>(slotSize64);
    const uint32_t slotStride = static_cast<uint32_t>(stride64);
    if (LoadRelaxed(view_, kOffSlotSize) != slotSize || LoadRelaxed(view_, kOffSlotStride) != slotStride ||
        LoadRelaxed(view_, kOffSlotsOffset) != kShmHeaderSize) {
        lastError_ = L"header layout does not match NV12 geometry";
        return false;
    }
    const uint64_t totalSize = static_cast<uint64_t>(kShmHeaderSize) +
                               static_cast<uint64_t>(slotStride) * static_cast<uint64_t>(kShmSlotCount);
    if (totalSize > static_cast<uint64_t>(viewSize_)) {
        lastError_ = L"mapping is smaller than the declared slots";
        return false;
    }
    const uint32_t state = LoadAcquire(view_, kOffState);
    if (!ValidState(state)) {
        lastError_ = L"corrupt triple-buffer state";
        return false;
    }

    width_ = width;
    height_ = height;
    slotSize_ = slotSize;
    slotStride_ = slotStride;
    slotsOffset_ = kShmHeaderSize;
    readSlot_ = state & 0x3u;
    lastSeq_ = 0;
    poisoned_ = false;
    return true;
}

ShmReadResult ShmReader::ReadLatest(std::vector<uint8_t>* out, ShmFrameInfo* info) {
    if (view_ == nullptr || out == nullptr) {
        return ShmReadResult::Error;
    }
    if (poisoned_) {
        return ShmReadResult::Error;
    }

    // Atomically swap the shared middle slot with our read slot, keeping
    // (middle, reader) consistent against concurrent writer CAS operations.
    std::atomic_ref<uint32_t> stateWord(*reinterpret_cast<uint32_t*>(view_ + kOffState));
    uint32_t slot = 0;
    for (;;) {
        uint32_t state = stateWord.load(std::memory_order_seq_cst);
        const uint32_t middle = (state >> 2) & 0x3u;
        const uint32_t reader = state & 0x3u;
        if (!ValidState(state) || reader != readSlot_) {
            poisoned_ = true;
            lastError_ = L"corrupt triple-buffer state";
            return ShmReadResult::Error;
        }
        // New middle = old reader slot; new reader slot = old middle.
        const uint32_t desired = ((reader & 0x3u) << 2) | (middle & 0x3u);
        if (stateWord.compare_exchange_strong(state, desired, std::memory_order_seq_cst,
                                              std::memory_order_seq_cst)) {
            readSlot_ = middle;
            slot = middle;
            break;
        }
    }

    std::atomic_ref<uint32_t> seqWord(
        *reinterpret_cast<uint32_t*>(view_ + kOffSlotSeqBase + static_cast<size_t>(slot) * sizeof(uint32_t)));
    const uint32_t seq = seqWord.load(std::memory_order_acquire);
    if (!SeqIsNewer(seq, lastSeq_)) {
        return ShmReadResult::NoNewFrame;
    }
    const size_t offset = static_cast<size_t>(slotsOffset_) + static_cast<size_t>(slot) * slotStride_;
    if (offset > viewSize_ || slotSize_ > viewSize_ - offset) {
        poisoned_ = true;
        lastError_ = L"slot extends past the mapping";
        return ShmReadResult::Error;
    }
    try {
        out->resize(slotSize_);
    } catch (...) {
        poisoned_ = true;
        lastError_ = L"out of memory allocating the frame buffer";
        return ShmReadResult::Error;
    }
    std::memcpy(out->data(), view_ + offset, slotSize_);
    lastSeq_ = seq;
    if (info != nullptr) {
        info->seq = seq;
        info->width = width_;
        info->height = height_;
    }
    return ShmReadResult::NewFrame;
}

bool ShmReader::IsBackingCurrent() const {
    if (view_ == nullptr || mappingPath_.empty()) {
        return false;
    }
    HANDLE probe = CreateFileW(mappingPath_.c_str(), FILE_READ_ATTRIBUTES,
                               FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
                               FILE_ATTRIBUTE_NORMAL, nullptr);
    if (probe == INVALID_HANDLE_VALUE) {
        return false;
    }
    BY_HANDLE_FILE_INFORMATION info = {};
    const bool ok = GetFileInformationByHandle(probe, &info) != 0;
    CloseHandle(probe);
    if (!ok) {
        return false;
    }
    return info.dwVolumeSerialNumber == volumeSerial_ && info.nFileIndexHigh == fileIndexHigh_ &&
           info.nFileIndexLow == fileIndexLow_;
}

}  // namespace vcam
