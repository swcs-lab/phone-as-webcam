// Synthetic phone-as-webcam SHM publisher used by the win-vcam test scripts.
//
// It implements the publisher half of the documented triple-buffered NV12
// shared-memory contract (crates/phone-as-webcam-sinks/src/shm.rs) using
// shared_memory 0.12.x's Windows backing layout:
//   %TEMP%\shared_memory-rs\<name>   file-backed named mapping
//   %TEMP%\phone-as-webcam-sinks-locks\<name>.lock   optional held reader lock
//
// Test-only tool; not part of the installed virtual camera.
#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <thread>
#include <vector>

#include <windows.h>

namespace {

constexpr uint32_t kShmMagic = 0x49524E46u;
constexpr uint32_t kShmVersion = 1u;
constexpr uint32_t kShmSlotCount = 3u;
constexpr uint32_t kShmHeaderSize = 64u;
constexpr uint32_t kShmMaxDimension = 8192u;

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

std::atomic<bool> g_stop{false};

BOOL WINAPI ConsoleCtrlHandler(DWORD type) {
    if (type == CTRL_C_EVENT || type == CTRL_BREAK_EVENT || type == CTRL_CLOSE_EVENT) {
        g_stop.store(true);
        return TRUE;
    }
    return FALSE;
}

uint32_t AtomicLoad(const uint8_t* base, size_t offset, std::memory_order order) {
    std::atomic_ref<uint32_t> word(*reinterpret_cast<uint32_t*>(const_cast<uint8_t*>(base) + offset));
    return word.load(order);
}

void AtomicStore(uint8_t* base, size_t offset, uint32_t value, std::memory_order order) {
    std::atomic_ref<uint32_t> word(*reinterpret_cast<uint32_t*>(base + offset));
    word.store(value, order);
}

bool ValidState(uint32_t state) {
    if ((state & ~0xFu) != 0) return false;
    const uint32_t middle = (state >> 2) & 0x3u;
    const uint32_t reader = state & 0x3u;
    return middle < kShmSlotCount && reader < kShmSlotCount && middle != reader;
}

bool IsWindowsReservedName(const std::wstring& name) {
    size_t dot = name.find(L'.');
    std::wstring base = (dot == std::wstring::npos) ? name : name.substr(0, dot);
    for (wchar_t& ch : base) {
        if (ch >= L'a' && ch <= L'z') ch = static_cast<wchar_t>(ch - L'a' + L'A');
    }
    if (base == L"CON" || base == L"PRN" || base == L"AUX" || base == L"NUL") return true;
    if (base.size() == 4 && (base.compare(0, 3, L"COM") == 0 || base.compare(0, 3, L"LPT") == 0)) {
        return base[3] >= L'1' && base[3] <= L'9';
    }
    return false;
}

bool IsValidShmName(const std::wstring& name) {
    if (name.empty() || name.size() > 128 || name.back() == L'.' || IsWindowsReservedName(name)) return false;
    for (const wchar_t ch : name) {
        const bool ok = (ch >= L'0' && ch <= L'9') || (ch >= L'A' && ch <= L'Z') ||
                        (ch >= L'a' && ch <= L'z') || ch == L'_' || ch == L'-' || ch == L'.';
        if (!ok) return false;
    }
    return true;
}

std::wstring TempDirectory() {
    std::wstring buffer(32768, L'\0');
    const DWORD length = GetTempPathW(static_cast<DWORD>(buffer.size()), buffer.data());
    if (length == 0 || length >= buffer.size()) return std::wstring();
    buffer.resize(length);
    return buffer;
}

std::wstring JoinPath(const std::wstring& dir, const std::wstring& leaf) {
    if (dir.empty() || dir.back() == L'\\' || dir.back() == L'/') return dir + leaf;
    return dir + L"\\" + leaf;
}

void PrintError(const wchar_t* what, DWORD code) {
    std::fwprintf(stderr, L"vcam-shm-pub: %ls (win32=%lu)\n", what, code);
}

void RgbToYuv(const uint8_t rgb[3], uint8_t* y, uint8_t* u, uint8_t* v) {
    const int r = rgb[0], g = rgb[1], b = rgb[2];
    auto clamp = [](int value) { return static_cast<uint8_t>(value < 0 ? 0 : (value > 255 ? 255 : value)); };
    *y = clamp(16 + ((66 * r + 129 * g + 25 * b + 128) >> 8));
    *u = clamp(128 + ((-38 * r - 74 * g + 112 * b + 128) >> 8));
    *v = clamp(128 + ((112 * r - 94 * g - 18 * b + 128) >> 8));
}

void FillBlock(std::vector<uint8_t>& frame, uint32_t width, uint32_t height, uint32_t x0, uint32_t y0, uint32_t x1,
               uint32_t y1, const uint8_t rgb[3]) {
    uint8_t yy = 0, uu = 0, vv = 0;
    RgbToYuv(rgb, &yy, &uu, &vv);
    x1 = std::min(x1, width);
    y1 = std::min(y1, height);
    for (uint32_t y = y0; y < y1; ++y) {
        std::memset(frame.data() + static_cast<size_t>(y) * width + x0, yy, x1 - x0);
    }
    uint8_t* uv = frame.data() + static_cast<size_t>(width) * height;
    const uint32_t cx0 = x0 / 2;
    const uint32_t cx1 = std::min((x1 + 1) / 2, width / 2);
    const uint32_t cy0 = y0 / 2;
    const uint32_t cy1 = std::min((y1 + 1) / 2, height / 2);
    for (uint32_t cy = cy0; cy < cy1; ++cy) {
        for (uint32_t cx = cx0; cx < cx1; ++cx) {
            uv[static_cast<size_t>(cy) * width + 2 * cx] = uu;
            uv[static_cast<size_t>(cy) * width + 2 * cx + 1] = vv;
        }
    }
}

struct PatternSpec {
    std::wstring kind = L"quad";  // quad | split | solid | gradient
    uint8_t color[3] = {128, 128, 128};
    uint8_t top[3] = {255, 0, 0};
    uint8_t bottom[3] = {0, 0, 255};
};

void BuildStaticFrame(const PatternSpec& pattern, uint32_t width, uint32_t height, std::vector<uint8_t>& frame) {
    const size_t ySize = static_cast<size_t>(width) * height;
    frame.assign(ySize * 3 / 2, 0);
    if (pattern.kind == L"solid") {
        FillBlock(frame, width, height, 0, 0, width, height, pattern.color);
    } else if (pattern.kind == L"split") {
        FillBlock(frame, width, height, 0, 0, width, height / 2, pattern.top);
        FillBlock(frame, width, height, 0, height / 2, width, height, pattern.bottom);
    } else {
        // quad: top-left red, top-right green, bottom-left blue, bottom-right white
        const uint8_t red[3] = {255, 0, 0};
        const uint8_t green[3] = {0, 255, 0};
        const uint8_t blue[3] = {0, 0, 255};
        const uint8_t white[3] = {255, 255, 255};
        FillBlock(frame, width, height, 0, 0, width / 2, height / 2, red);
        FillBlock(frame, width, height, width / 2, 0, width, height / 2, green);
        FillBlock(frame, width, height, 0, height / 2, width / 2, height, blue);
        FillBlock(frame, width, height, width / 2, height / 2, width, height, white);
    }
}

void BuildGradientFrame(uint32_t width, uint32_t height, uint64_t index, std::vector<uint8_t>& frame) {
    const size_t ySize = static_cast<size_t>(width) * height;
    frame.assign(ySize * 3 / 2, 0);
    const uint32_t shift = static_cast<uint32_t>((index * 8) % width);
    for (uint32_t y = 0; y < height; ++y) {
        uint8_t* row = frame.data() + static_cast<size_t>(y) * width;
        for (uint32_t x = 0; x < width; ++x) {
            const uint32_t sx = (x + shift) % width;
            row[x] = static_cast<uint8_t>(16 + (sx * 219u) / (width > 1 ? width - 1 : 1));
        }
    }
    std::memset(frame.data() + ySize, 128, ySize / 2);
}

class Publisher {
public:
    Publisher() = default;
    ~Publisher() { Close(); }
    Publisher(const Publisher&) = delete;
    Publisher& operator=(const Publisher&) = delete;

    bool Create(const std::wstring& name, uint32_t width, uint32_t height, bool badMagic = false) {
        if (!IsValidShmName(name)) {
            std::fwprintf(stderr, L"vcam-shm-pub: invalid mapping name\n");
            return false;
        }
        if (width == 0 || height == 0 || (width & 1u) != 0 || (height & 1u) != 0 || width > kShmMaxDimension ||
            height > kShmMaxDimension) {
            std::fwprintf(stderr, L"vcam-shm-pub: dimensions must be non-zero, even and <= %u\n", kShmMaxDimension);
            return false;
        }
        name_ = name;
        width_ = width;
        height_ = height;
        const uint64_t pixels = static_cast<uint64_t>(width) * height;
        slotSize_ = static_cast<uint32_t>(pixels + pixels / 2);
        slotStride_ = static_cast<uint32_t>((static_cast<uint64_t>(slotSize_) + 63u) & ~uint64_t(63u));
        const uint64_t total = static_cast<uint64_t>(kShmHeaderSize) +
                               static_cast<uint64_t>(slotStride_) * kShmSlotCount;
        totalSize_ = static_cast<size_t>(total);

        const std::wstring temp = TempDirectory();
        if (temp.empty()) {
            PrintError(L"cannot resolve temp directory", GetLastError());
            return false;
        }
        const std::wstring dir = JoinPath(temp, L"shared_memory-rs");
        if (!CreateDirectoryW(dir.c_str(), nullptr) && GetLastError() != ERROR_ALREADY_EXISTS) {
            PrintError(L"cannot create shared_memory-rs directory", GetLastError());
            return false;
        }
        path_ = JoinPath(dir, name);

        file_ = CreateFileW(path_.c_str(), GENERIC_READ | GENERIC_WRITE,
                            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, CREATE_NEW,
                            FILE_ATTRIBUTE_TEMPORARY, nullptr);
        if (file_ == INVALID_HANDLE_VALUE) {
            PrintError(L"cannot create backing file (leftover mapping file?)", GetLastError());
            return false;
        }
        map_ = CreateFileMappingW(file_, nullptr, PAGE_READWRITE, static_cast<DWORD>(total >> 32),
                                  static_cast<DWORD>(total & 0xFFFFFFFFu), name.c_str());
        if (map_ == nullptr) {
            PrintError(L"CreateFileMappingW failed", GetLastError());
            Close();
            return false;
        }
        if (GetLastError() == ERROR_ALREADY_EXISTS) {
            std::fwprintf(stderr, L"vcam-shm-pub: mapping '%ls' already exists\n", name.c_str());
            Close();
            return false;
        }
        view_ = static_cast<uint8_t*>(MapViewOfFile(map_, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, 0));
        if (view_ == nullptr) {
            PrintError(L"MapViewOfFile failed", GetLastError());
            Close();
            return false;
        }
        std::memset(view_, 0, kShmHeaderSize);
        AtomicStore(view_, kOffVersion, kShmVersion, std::memory_order_relaxed);
        AtomicStore(view_, kOffWidth, width_, std::memory_order_relaxed);
        AtomicStore(view_, kOffHeight, height_, std::memory_order_relaxed);
        AtomicStore(view_, kOffPixelFormat, 0, std::memory_order_relaxed);
        AtomicStore(view_, kOffSlotCount, kShmSlotCount, std::memory_order_relaxed);
        AtomicStore(view_, kOffSlotSize, slotSize_, std::memory_order_relaxed);
        AtomicStore(view_, kOffSlotStride, slotStride_, std::memory_order_relaxed);
        AtomicStore(view_, kOffSlotsOffset, kShmHeaderSize, std::memory_order_relaxed);
        AtomicStore(view_, kOffState, (1u << 2) | 2u, std::memory_order_relaxed);
        for (uint32_t i = 0; i < kShmSlotCount; ++i) {
            AtomicStore(view_, kOffSlotSeqBase + i * 4u, 0, std::memory_order_relaxed);
        }
        std::atomic_thread_fence(std::memory_order_release);
        // --bad-magic publishes a deliberately invalid header magic so tests
        // can verify that readers reject corrupt mappings.
        AtomicStore(view_, kOffMagic, badMagic ? 0x12345678u : kShmMagic, std::memory_order_release);
        seq_ = 0;
        writeSlot_ = 0;
        return true;
    }

    bool Publish(const std::vector<uint8_t>& frame, uint32_t* seqOut) {
        if (view_ == nullptr || frame.size() != slotSize_) return false;
        const uint32_t slot = writeSlot_;
        uint8_t* dst = view_ + kShmHeaderSize + static_cast<size_t>(slot) * slotStride_;
        std::memcpy(dst, frame.data(), slotSize_);
        const uint32_t publishedSeq = (seq_ == 0xFFFFFFFFu) ? 1u : (seq_ + 1u);
        AtomicStore(view_, kOffSlotSeqBase + slot * 4u, publishedSeq, std::memory_order_release);

        std::atomic_ref<uint32_t> state(*reinterpret_cast<uint32_t*>(view_ + kOffState));
        for (;;) {
            uint32_t current = state.load(std::memory_order_seq_cst);
            const uint32_t middle = (current >> 2) & 0x3u;
            const uint32_t reader = current & 0x3u;
            if (!ValidState(current) || slot == middle || slot == reader) {
                std::fwprintf(stderr, L"vcam-shm-pub: corrupt state 0x%08X (write slot %u)\n", current, slot);
                return false;
            }
            const uint32_t desired = ((slot & 0x3u) << 2) | reader;
            if (state.compare_exchange_strong(current, desired, std::memory_order_seq_cst,
                                              std::memory_order_seq_cst)) {
                seq_ = publishedSeq;
                writeSlot_ = middle;
                if (seqOut != nullptr) *seqOut = publishedSeq;
                return true;
            }
        }
    }

    uint32_t last_seq() const { return seq_; }
    const std::wstring& path() const { return path_; }

    void Close() {
        if (view_ != nullptr) {
            // Emulate shared_memory's owner Drop: mark delete-on-close, rename
            // to <name>_deleted, then drop the view and handles.
            HANDLE del = CreateFileW(path_.c_str(), GENERIC_READ | GENERIC_WRITE | DELETE,
                                     FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
                                     FILE_ATTRIBUTE_TEMPORARY | FILE_FLAG_DELETE_ON_CLOSE, nullptr);
            if (del != INVALID_HANDLE_VALUE) {
                const std::wstring deletedPath = path_ + L"_deleted";
                MoveFileExW(path_.c_str(), deletedPath.c_str(), 0);
            }
            UnmapViewOfFile(view_);
            view_ = nullptr;
            if (map_ != nullptr) {
                CloseHandle(map_);
                map_ = nullptr;
            }
            if (file_ != INVALID_HANDLE_VALUE) {
                CloseHandle(file_);
                file_ = INVALID_HANDLE_VALUE;
            }
            if (del != INVALID_HANDLE_VALUE) {
                CloseHandle(del);
            }
        } else {
            if (map_ != nullptr) {
                CloseHandle(map_);
                map_ = nullptr;
            }
            if (file_ != INVALID_HANDLE_VALUE) {
                CloseHandle(file_);
                file_ = INVALID_HANDLE_VALUE;
                // Failed creation before a view existed: remove the file we
                // just created so a failed run never leaves a stale backing file.
                if (!path_.empty()) {
                    DeleteFileW(path_.c_str());
                }
            }
        }
    }

private:
    std::wstring name_;
    std::wstring path_;
    HANDLE file_ = INVALID_HANDLE_VALUE;
    HANDLE map_ = nullptr;
    uint8_t* view_ = nullptr;
    size_t totalSize_ = 0;
    uint32_t width_ = 0;
    uint32_t height_ = 0;
    uint32_t slotSize_ = 0;
    uint32_t slotStride_ = 0;
    uint32_t seq_ = 0;
    uint32_t writeSlot_ = 0;
};

HANDLE AcquireReaderLock(const std::wstring& name) {
    const std::wstring temp = TempDirectory();
    if (temp.empty()) return INVALID_HANDLE_VALUE;
    const std::wstring dir = JoinPath(temp, L"phone-as-webcam-sinks-locks");
    if (!CreateDirectoryW(dir.c_str(), nullptr) && GetLastError() != ERROR_ALREADY_EXISTS) {
        return INVALID_HANDLE_VALUE;
    }
    const std::wstring path = JoinPath(dir, name + L".lock");
    HANDLE lock = CreateFileW(path.c_str(), GENERIC_READ | GENERIC_WRITE,
                              FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_ALWAYS,
                              FILE_ATTRIBUTE_NORMAL, nullptr);
    if (lock == INVALID_HANDLE_VALUE) return INVALID_HANDLE_VALUE;
    OVERLAPPED overlapped = {};
    if (!LockFileEx(lock, LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, 0xFFFFFFFFu, 0xFFFFFFFFu,
                    &overlapped)) {
        CloseHandle(lock);
        return INVALID_HANDLE_VALUE;
    }
    return lock;
}

void ReleaseReaderLock(HANDLE lock) {
    if (lock == INVALID_HANDLE_VALUE || lock == nullptr) return;
    OVERLAPPED overlapped = {};
    UnlockFileEx(lock, 0, 0xFFFFFFFFu, 0xFFFFFFFFu, &overlapped);
    CloseHandle(lock);
}

bool ParseRgb(const wchar_t* text, uint8_t out[3]) {
    unsigned r = 0, g = 0, b = 0;
    if (swscanf_s(text, L"%u,%u,%u", &r, &g, &b) != 3) return false;
    if (r > 255 || g > 255 || b > 255) return false;
    out[0] = static_cast<uint8_t>(r);
    out[1] = static_cast<uint8_t>(g);
    out[2] = static_cast<uint8_t>(b);
    return true;
}

struct Options {
    std::wstring name = L"phone_as_webcam_nv12_v1";
    uint32_t width = 1280;
    uint32_t height = 720;
    double seconds = 5.0;
    double fps = 30.0;
    uint32_t readerLockMs = 0;
    bool tryReaderLock = false;
    bool badMagic = false;
    PatternSpec pattern;
    bool quiet = false;
};

void PrintUsage() {
    std::fwprintf(stderr,
                  L"usage: vcam-shm-pub [--name NAME] [--width W] [--height H] [--seconds S] [--fps F]\n"
                  L"                    [--pattern quad|split|solid|gradient] [--color R,G,B]\n"
                  L"                    [--top R,G,B] [--bottom R,G,B] [--reader-lock MS] [--bad-magic] [--quiet]\n"
                  L"       vcam-shm-pub [--name NAME] --try-reader-lock\n");
}

bool ParseArgs(int argc, wchar_t** argv, Options* out) {
    for (int i = 1; i < argc; ++i) {
        const std::wstring arg = argv[i];
        auto needValue = [&]() -> const wchar_t* {
            if (i + 1 >= argc) {
                PrintUsage();
                return nullptr;
            }
            return argv[++i];
        };
        if (arg == L"--help" || arg == L"-h") {
            PrintUsage();
            return false;
        } else if (arg == L"--name") {
            const wchar_t* v = needValue();
            if (!v) return false;
            out->name = v;
        } else if (arg == L"--width") {
            const wchar_t* v = needValue();
            if (!v) return false;
            out->width = wcstoul(v, nullptr, 10);
        } else if (arg == L"--height") {
            const wchar_t* v = needValue();
            if (!v) return false;
            out->height = wcstoul(v, nullptr, 10);
        } else if (arg == L"--seconds") {
            const wchar_t* v = needValue();
            if (!v) return false;
            out->seconds = wcstod(v, nullptr);
        } else if (arg == L"--fps") {
            const wchar_t* v = needValue();
            if (!v) return false;
            out->fps = wcstod(v, nullptr);
        } else if (arg == L"--reader-lock") {
            const wchar_t* v = needValue();
            if (!v) return false;
            out->readerLockMs = wcstoul(v, nullptr, 10);
        } else if (arg == L"--pattern") {
            const wchar_t* v = needValue();
            if (!v) return false;
            out->pattern.kind = v;
        } else if (arg == L"--color") {
            const wchar_t* v = needValue();
            if (!v || !ParseRgb(v, out->pattern.color)) return false;
        } else if (arg == L"--top") {
            const wchar_t* v = needValue();
            if (!v || !ParseRgb(v, out->pattern.top)) return false;
        } else if (arg == L"--bottom") {
            const wchar_t* v = needValue();
            if (!v || !ParseRgb(v, out->pattern.bottom)) return false;
        } else if (arg == L"--try-reader-lock") {
            out->tryReaderLock = true;
        } else if (arg == L"--bad-magic") {
            out->badMagic = true;
        } else if (arg == L"--quiet") {
            out->quiet = true;
        } else {
            std::fwprintf(stderr, L"vcam-shm-pub: unknown argument '%ls'\n", arg.c_str());
            PrintUsage();
            return false;
        }
    }
    if (out->pattern.kind != L"quad" && out->pattern.kind != L"split" && out->pattern.kind != L"solid" &&
        out->pattern.kind != L"gradient") {
        std::fwprintf(stderr, L"vcam-shm-pub: unknown pattern\n");
        return false;
    }
    if (out->fps <= 0.0 || out->seconds <= 0.0) return false;
    return true;
}

}  // namespace

int wmain(int argc, wchar_t** argv) {
    Options options;
    if (!ParseArgs(argc, argv, &options)) {
        return 2;
    }
    SetConsoleCtrlHandler(ConsoleCtrlHandler, TRUE);

    if (options.tryReaderLock) {
        // Test probe: just check whether the exclusive single-reader lock for
        // this mapping name can be taken right now.
        if (!IsValidShmName(options.name)) {
            return 2;
        }
        HANDLE probe = AcquireReaderLock(options.name);
        if (probe == INVALID_HANDLE_VALUE) {
            std::fwprintf(stdout, L"vcam-shm-pub: reader lock busy for '%ls'\n", options.name.c_str());
            return 3;
        }
        ReleaseReaderLock(probe);
        std::fwprintf(stdout, L"vcam-shm-pub: reader lock is free for '%ls'\n", options.name.c_str());
        return 0;
    }

    Publisher publisher;
    if (!publisher.Create(options.name, options.width, options.height, options.badMagic)) {
        return 1;
    }

    HANDLE readerLock = INVALID_HANDLE_VALUE;
    if (options.readerLockMs > 0) {
        readerLock = AcquireReaderLock(options.name);
        if (readerLock == INVALID_HANDLE_VALUE) {
            PrintError(L"cannot acquire reader lock for --reader-lock", GetLastError());
            return 1;
        }
    }

    if (!options.quiet) {
        std::fwprintf(stdout, L"vcam-shm-pub: publishing %ux%u %ls on '%ls' (%.1fs @ %.1f fps, lock=%lums)\n",
                      options.width, options.height, options.pattern.kind.c_str(), options.name.c_str(),
                      options.seconds, options.fps, static_cast<unsigned long>(options.readerLockMs));
        std::fflush(stdout);
    }

    const bool animated = options.pattern.kind == L"gradient";
    std::vector<uint8_t> frame;
    if (!animated) {
        BuildStaticFrame(options.pattern, options.width, options.height, frame);
    }

    using clock = std::chrono::steady_clock;
    const auto start = clock::now();
    const uint64_t totalFrames = static_cast<uint64_t>(std::llround(options.seconds * options.fps));
    const auto lockReleaseAt = start + std::chrono::milliseconds(options.readerLockMs);
    uint64_t published = 0;
    bool lockReleased = false;

    for (uint64_t i = 0; i < totalFrames && !g_stop.load(); ++i) {
        if (animated) {
            BuildGradientFrame(options.width, options.height, i, frame);
        }
        if (!publisher.Publish(frame, nullptr)) {
            ReleaseReaderLock(readerLock);
            return 1;
        }
        ++published;
        if (readerLock != INVALID_HANDLE_VALUE && !lockReleased && options.readerLockMs > 0 &&
            clock::now() >= lockReleaseAt) {
            ReleaseReaderLock(readerLock);
            readerLock = INVALID_HANDLE_VALUE;
            lockReleased = true;
            if (!options.quiet) {
                std::fwprintf(stdout, L"vcam-shm-pub: released reader lock after %lu ms\n",
                              static_cast<unsigned long>(options.readerLockMs));
                std::fflush(stdout);
            }
        }
        const auto next = start + std::chrono::nanoseconds(
                                      static_cast<int64_t>((static_cast<double>(i + 1) * 1e9) / options.fps));
        std::this_thread::sleep_until(next);
    }

    ReleaseReaderLock(readerLock);
    const uint32_t finalSeq = publisher.last_seq();
    publisher.Close();

    if (!options.quiet) {
        std::fwprintf(stdout, L"vcam-shm-pub: done frames=%llu last_seq=%u\n",
                      static_cast<unsigned long long>(published), finalSeq);
    }
    return 0;
}
