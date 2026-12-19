#include "cross_shm_reader.h"

#include <atomic>
#include <cwctype>
#include <cstring>

namespace vcam_mf {

namespace {

constexpr uint32_t kPixelFormatNv12 = 0;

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

constexpr auto kPointerCheckInterval = std::chrono::milliseconds(400);

constexpr uint32_t PackState(uint32_t middle, uint32_t reader) {
    return ((middle & 0x3u) << 2) | (reader & 0x3u);
}
constexpr uint32_t StateMiddle(uint32_t state) { return (state >> 2) & 0x3u; }
constexpr uint32_t StateReader(uint32_t state) { return state & 0x3u; }
constexpr bool ValidState(uint32_t state) {
    if ((state & ~0xFu) != 0) {
        return false;
    }
    const uint32_t middle = StateMiddle(state);
    const uint32_t reader = StateReader(state);
    return middle < kShmSlotCount && reader < kShmSlotCount && middle != reader;
}
constexpr bool SeqIsNewer(uint32_t seq, uint32_t last) {
    if (seq == 0) {
        return false;
    }
    if (last == 0) {
        return true;
    }
    const uint32_t diff = seq - last;
    return diff != 0 && diff < 0x80000000u;
}

uint32_t LoadU32(const uint8_t* base, size_t offset, std::memory_order order) {
    auto* ptr = reinterpret_cast<uint32_t*>(const_cast<uint8_t*>(base) + offset);
    std::atomic_ref<uint32_t> ref(*ptr);
    return ref.load(order);
}

void StoreU32(uint8_t* base, size_t offset, uint32_t value, std::memory_order order) {
    auto* ptr = reinterpret_cast<uint32_t*>(base + offset);
    std::atomic_ref<uint32_t> ref(*ptr);
    ref.store(value, order);
}

bool CasU32(uint8_t* base, size_t offset, uint32_t expected, uint32_t desired) {
    auto* ptr = reinterpret_cast<uint32_t*>(base + offset);
    std::atomic_ref<uint32_t> ref(*ptr);
    return ref.compare_exchange_strong(expected, desired, std::memory_order_seq_cst,
                                       std::memory_order_seq_cst);
}

bool IsAsciiNameChar(wchar_t ch) {
    return (ch >= L'0' && ch <= L'9') || (ch >= L'A' && ch <= L'Z') || (ch >= L'a' && ch <= L'z') ||
           ch == L'_' || ch == L'-' || ch == L'.';
}

bool IsAllDigits(const std::wstring& text) {
    if (text.empty()) {
        return false;
    }
    for (const wchar_t ch : text) {
        if (ch < L'0' || ch > L'9') {
            return false;
        }
    }
    return true;
}

bool IsAllHex(const std::wstring& text) {
    if (text.empty()) {
        return false;
    }
    for (const wchar_t ch : text) {
        const bool digit = ch >= L'0' && ch <= L'9';
        const bool lower = ch >= L'a' && ch <= L'f';
        const bool upper = ch >= L'A' && ch <= L'F';
        if (!digit && !lower && !upper) {
            return false;
        }
    }
    return true;
}

bool IsReservedShmName(const std::wstring& name) {
    std::wstring base;
    for (const wchar_t ch : name) {
        if (ch == L'.') {
            break;
        }
        base.push_back((ch >= L'a' && ch <= L'z') ? static_cast<wchar_t>(ch - L'a' + L'A') : ch);
    }
    if (base == L"CON" || base == L"PRN" || base == L"AUX" || base == L"NUL") {
        return true;
    }
    return base.size() == 4 && (base.compare(0, 3, L"COM") == 0 || base.compare(0, 3, L"LPT") == 0) &&
           base[3] >= L'1' && base[3] <= L'9';
}

bool ValidateShmName(const std::wstring& name) {
    if (name.empty() || name.size() > 128 || name.back() == L'.' || IsReservedShmName(name)) {
        return false;
    }
    for (const wchar_t ch : name) {
        if (!IsAsciiNameChar(ch)) {
            return false;
        }
    }
    return true;
}

bool ValidateBackingName(const std::wstring& name, const std::wstring& candidate) {
    const std::wstring prefix = name + L".";
    if (candidate.size() <= prefix.size() + 4 || candidate.compare(0, prefix.size(), prefix) != 0) {
        return false;
    }
    if (candidate.compare(candidate.size() - 4, 4, L".shm") != 0) {
        return false;
    }
    const std::wstring stem = candidate.substr(prefix.size(), candidate.size() - prefix.size() - 4);
    // Generated format: <pid>.<hex-nanos>.<count>.shm (exactly three parts).
    const size_t first = stem.find(L'.');
    if (first == std::wstring::npos) {
        return false;
    }
    const size_t second = stem.find(L'.', first + 1);
    if (second == std::wstring::npos || stem.find(L'.', second + 1) != std::wstring::npos) {
        return false;
    }
    return IsAllDigits(stem.substr(0, first)) && IsAllHex(stem.substr(first + 1, second - first - 1)) &&
           IsAllDigits(stem.substr(second + 1));
}

std::wstring TrimWhitespace(const std::wstring& text) {
    size_t begin = 0;
    size_t end = text.size();
    while (begin < end && std::iswspace(text[begin]) != 0) {
        ++begin;
    }
    while (end > begin && std::iswspace(text[end - 1]) != 0) {
        --end;
    }
    return text.substr(begin, end - begin);
}

bool ReadPointerFile(const std::wstring& dir, const std::wstring& name, std::wstring* out) {
    const std::wstring path = dir + L"\\" + name + L".current";
    HANDLE file = CreateFileW(path.c_str(), GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                              nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (file == INVALID_HANDLE_VALUE) {
        return false;
    }
    char buffer[512] = {};
    DWORD read = 0;
    const BOOL ok = ReadFile(file, buffer, sizeof(buffer) - 1, &read, nullptr);
    CloseHandle(file);
    if (!ok || read == 0 || read >= sizeof(buffer) - 1) {
        return false;
    }
    std::wstring text;
    text.reserve(read);
    for (DWORD i = 0; i < read; ++i) {
        const auto byte = static_cast<unsigned char>(buffer[i]);
        if (byte == '\r' || byte == '\n' || byte == 0) {
            if (!text.empty()) {
                break;
            }
            continue;
        }
        if (byte < 0x20 || byte >= 0x7F) {
            return false;
        }
        text.push_back(static_cast<wchar_t>(byte));
    }
    text = TrimWhitespace(text);
    if (!ValidateBackingName(name, text)) {
        return false;
    }
    *out = text;
    return true;
}

}  // namespace

CrossShmReader::~CrossShmReader() {
    Close();
}

bool CrossShmReader::Open(const std::wstring& dir, const std::wstring& name) {
    Close();
    lastError_.clear();
    if (!ValidateShmName(name)) {
        lastError_ = L"invalid shared-memory name";
        return false;
    }
    dir_ = dir;
    name_ = name;

    const DWORD attrs = GetFileAttributesW(dir_.c_str());
    if (attrs == INVALID_FILE_ATTRIBUTES || (attrs & FILE_ATTRIBUTE_DIRECTORY) == 0) {
        lastError_ = L"cross-session shm directory does not exist";
        return false;
    }

    const std::wstring lockPath = dir_ + L"\\" + name_ + L".lock";
    HANDLE lockFile = CreateFileW(lockPath.c_str(), GENERIC_READ | GENERIC_WRITE,
                                  FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr,
                                  OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (lockFile == INVALID_HANDLE_VALUE) {
        lastError_ = L"failed to open cross-session reader lock";
        return false;
    }
    OVERLAPPED ov = {};
    if (!LockFileEx(lockFile, LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, 0xFFFFFFFFu, 0xFFFFFFFFu,
                    &ov)) {
        CloseHandle(lockFile);
        lastError_ = L"another frame reader is already active for this cross-session mapping";
        return false;
    }
    lockFile_ = lockFile;
    poisoned_ = false;
    lastSeq_ = 0;
    nextPointerCheck_ = std::chrono::steady_clock::time_point{};
    RefreshPointer();
    return true;
}

void CrossShmReader::CloseBacking() {
    if (view_ != nullptr) {
        UnmapViewOfFile(view_);
        view_ = nullptr;
    }
    if (mapping_ != nullptr) {
        CloseHandle(mapping_);
        mapping_ = nullptr;
    }
    if (file_ != INVALID_HANDLE_VALUE) {
        CloseHandle(file_);
        file_ = INVALID_HANDLE_VALUE;
    }
    currentFile_.clear();
    viewSize_ = 0;
    width_ = 0;
    height_ = 0;
    slotSize_ = 0;
    slotStride_ = 0;
    slotsOffset_ = 0;
    readSlot_ = 0;
    lastSeq_ = 0;
}

void CrossShmReader::Close() {
    CloseBacking();
    if (lockFile_ != INVALID_HANDLE_VALUE) {
        OVERLAPPED ov = {};
        UnlockFileEx(lockFile_, 0, 0xFFFFFFFFu, 0xFFFFFFFFu, &ov);
        CloseHandle(lockFile_);
        lockFile_ = INVALID_HANDLE_VALUE;
    }
    poisoned_ = false;
    lastSeq_ = 0;
    nextPointerCheck_ = std::chrono::steady_clock::time_point{};
}

void CrossShmReader::TryAttach(const std::wstring& candidate) {
    if (!ValidateBackingName(name_, candidate)) {
        return;
    }
    const std::wstring path = dir_ + L"\\" + candidate;
    HANDLE file = CreateFileW(path.c_str(), GENERIC_READ | GENERIC_WRITE,
                              FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
                              FILE_ATTRIBUTE_NORMAL, nullptr);
    if (file == INVALID_HANDLE_VALUE) {
        return;
    }
    LARGE_INTEGER size = {};
    if (!GetFileSizeEx(file, &size) || size.QuadPart < static_cast<LONGLONG>(kShmHeaderSize) ||
        static_cast<ULONGLONG>(size.QuadPart) > static_cast<ULONGLONG>(SIZE_MAX)) {
        CloseHandle(file);
        return;
    }
    HANDLE mapping = CreateFileMappingW(file, nullptr, PAGE_READWRITE, 0, 0, nullptr);
    if (mapping == nullptr) {
        CloseHandle(file);
        return;
    }
    void* view = MapViewOfFile(mapping, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, 0);
    if (view == nullptr) {
        CloseHandle(mapping);
        CloseHandle(file);
        return;
    }
    file_ = file;
    mapping_ = mapping;
    view_ = static_cast<uint8_t*>(view);
    viewSize_ = static_cast<size_t>(size.QuadPart);
    if (!ValidateHeader()) {
        CloseBacking();
        return;
    }
    currentFile_ = candidate;
    poisoned_ = false;
    lastSeq_ = 0;
}

bool CrossShmReader::ValidateHeader() {
    if (view_ == nullptr || viewSize_ < kShmHeaderSize) {
        lastError_ = L"mapping is smaller than the 64-byte header";
        return false;
    }
    const uint32_t magic = LoadU32(view_, kOffMagic, std::memory_order_acquire);
    if (magic != kShmMagic) {
        lastError_ = L"invalid shared-memory magic";
        return false;
    }
    if (LoadU32(view_, kOffVersion, std::memory_order_relaxed) != kShmVersion) {
        lastError_ = L"unsupported shared-memory version";
        return false;
    }
    const uint32_t width = LoadU32(view_, kOffWidth, std::memory_order_relaxed);
    const uint32_t height = LoadU32(view_, kOffHeight, std::memory_order_relaxed);
    if (width == 0 || height == 0 || (width & 1u) != 0 || (height & 1u) != 0 || width > kShmMaxDimension ||
        height > kShmMaxDimension) {
        lastError_ = L"invalid NV12 dimensions in header";
        return false;
    }
    if (LoadU32(view_, kOffPixelFormat, std::memory_order_relaxed) != kPixelFormatNv12) {
        lastError_ = L"unsupported pixel format in header";
        return false;
    }
    if (LoadU32(view_, kOffSlotCount, std::memory_order_relaxed) != kShmSlotCount) {
        lastError_ = L"unsupported slot count in header";
        return false;
    }
    const uint64_t pixels = static_cast<uint64_t>(width) * static_cast<uint64_t>(height);
    const uint64_t slotSize64 = pixels + pixels / 2;
    const uint64_t stride64 = (slotSize64 + 63u) & ~uint64_t(63u);
    if (slotSize64 > 0xFFFFFFFFu || stride64 > 0xFFFFFFFFu) {
        return false;
    }
    const auto slotSize = static_cast<uint32_t>(slotSize64);
    const auto slotStride = static_cast<uint32_t>(stride64);
    if (LoadU32(view_, kOffSlotSize, std::memory_order_relaxed) != slotSize ||
        LoadU32(view_, kOffSlotStride, std::memory_order_relaxed) != slotStride ||
        LoadU32(view_, kOffSlotsOffset, std::memory_order_relaxed) != kShmHeaderSize) {
        lastError_ = L"header layout does not match NV12 geometry";
        return false;
    }
    const uint64_t totalSize =
        static_cast<uint64_t>(kShmHeaderSize) + static_cast<uint64_t>(slotStride) * kShmSlotCount;
    if (totalSize > static_cast<uint64_t>(viewSize_)) {
        lastError_ = L"mapping is smaller than the declared slots";
        return false;
    }
    const uint32_t state = LoadU32(view_, kOffState, std::memory_order_acquire);
    if (!ValidState(state)) {
        lastError_ = L"corrupt triple-buffer state";
        return false;
    }
    width_ = width;
    height_ = height;
    slotSize_ = slotSize;
    slotStride_ = slotStride;
    slotsOffset_ = kShmHeaderSize;
    readSlot_ = StateReader(state);
    lastSeq_ = 0;
    return true;
}

void CrossShmReader::RefreshPointer() {
    if (lockFile_ == INVALID_HANDLE_VALUE) {
        return;
    }
    std::wstring candidate;
    const bool hasPointer = ReadPointerFile(dir_, name_, &candidate);
    if (hasPointer && candidate == currentFile_ && view_ != nullptr) {
        return;
    }
    if (!hasPointer && view_ == nullptr && currentFile_.empty()) {
        return;
    }
    CloseBacking();
    if (hasPointer) {
        TryAttach(candidate);
    }
}

CrossReadResult CrossShmReader::ReadLatest(std::vector<uint8_t>* out, uint32_t* width, uint32_t* height) {
    if (poisoned_) {
        return CrossReadResult::Error;
    }
    const auto now = std::chrono::steady_clock::now();
    if (now >= nextPointerCheck_) {
        nextPointerCheck_ = now + kPointerCheckInterval;
        RefreshPointer();
    }
    if (view_ == nullptr) {
        return CrossReadResult::NoNewFrame;
    }
    uint32_t readSlot = readSlot_;
    uint32_t slot = 0;
    for (;;) {
        const uint32_t state = LoadU32(view_, kOffState, std::memory_order_seq_cst);
        const uint32_t middle = StateMiddle(state);
        const uint32_t reader = StateReader(state);
        if (!ValidState(state) || reader != readSlot) {
            poisoned_ = true;
            lastError_ = L"corrupt triple-buffer state";
            return CrossReadResult::Error;
        }
        const uint32_t desired = PackState(reader, middle);
        if (CasU32(view_, kOffState, state, desired)) {
            readSlot = middle;
            slot = middle;
            break;
        }
    }
    readSlot_ = readSlot;
    const size_t seqOffset = kOffSlotSeqBase + static_cast<size_t>(slot) * sizeof(uint32_t);
    const uint32_t seq = LoadU32(view_, seqOffset, std::memory_order_acquire);
    if (!SeqIsNewer(seq, lastSeq_)) {
        return CrossReadResult::NoNewFrame;
    }
    const size_t offset = static_cast<size_t>(slotsOffset_) + static_cast<size_t>(slot) * slotStride_;
    if (offset + slotSize_ > viewSize_) {
        poisoned_ = true;
        lastError_ = L"slot extends past mapping";
        return CrossReadResult::Error;
    }
    out->resize(slotSize_);
    std::memcpy(out->data(), view_ + offset, slotSize_);
    lastSeq_ = seq;
    if (width != nullptr) {
        *width = width_;
    }
    if (height != nullptr) {
        *height = height_;
    }
    return CrossReadResult::NewFrame;
}

}  // namespace vcam_mf
