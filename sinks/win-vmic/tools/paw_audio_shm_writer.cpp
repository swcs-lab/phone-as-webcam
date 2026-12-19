// paw_audio_shm_writer.cpp - synthetic cross-session PCM producer for testing
// the phone-as-webcam virtual microphone without a phone or host session.
//
// It writes the v1 file-backed contract from src/paw_audio_shm.h: a unique
// backing file, an atomically published (rename) pointer file, a 64-byte
// header and a mono i16 LE ring at 48 kHz. Missing/stale/stopped -> the driver
// outputs silence.
//
// Build: see CMakeLists.txt in this directory or build.ps1 (cl.exe).
// This tool is user-mode and unrelated to driver loading; it was compiled only
// in a temp directory during scaffolding (see ../VERIFICATION.md).

#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>

#include <atomic>
#include <cerrno>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <cwchar>
#include <string>
#include <thread>

#include "../src/paw_audio_shm.h"
#include "../src/paw_pcm_ring.h"

namespace {

std::atomic<bool> g_stop{false};

BOOL WINAPI ConsoleCtrlHandler(DWORD ctrlType) {
    if (ctrlType == CTRL_C_EVENT || ctrlType == CTRL_BREAK_EVENT || ctrlType == CTRL_CLOSE_EVENT) {
        g_stop.store(true);
        return TRUE;
    }
    return FALSE;
}

struct Options {
    std::wstring dir;
    double seconds = 10.0;
    double toneHz = 440.0;
    int amplitude = 8000;
    uint32_t capacity = paw_audio::kDefaultRingCapacityFrames;
    bool mkdir = false;
    bool help = false;
};

void PrintUsage() {
    std::printf(
        "usage: paw_audio_shm_writer [options]\n"
        "  --dir <path>          output directory (default: %s, or env %s)\n"
        "  --seconds <n>         duration in seconds; 0 = until Ctrl+C (default 10)\n"
        "  --tone <hz>           sine frequency for the test signal; default 440\n"
        "  --amplitude <0..32767> sine peak amplitude (default 8000)\n"
        "  --capacity <frames>   ring capacity in frames, %u..%u (default %u)\n"
        "  --mkdir               create --dir if it does not exist\n"
        "  --help                show this help\n",
        paw_audio::kShmDirDefault, paw_audio::kShmDirEnv,
        paw_audio::kMinRingCapacityFrames, paw_audio::kMaxRingCapacityFrames,
        paw_audio::kDefaultRingCapacityFrames);
}

bool ParseU32(const wchar_t* text, uint32_t* out) {
    if (text == nullptr || out == nullptr || *text == L'\0') {
        return false;
    }
    wchar_t* end = nullptr;
    errno = 0;
    const unsigned long value = std::wcstoul(text, &end, 10);
    if (errno != 0 || end == text || *end != L'\0' || value > 0xFFFFFFFFul) {
        return false;
    }
    *out = static_cast<uint32_t>(value);
    return true;
}

bool ParseDouble(const wchar_t* text, double* out) {
    if (text == nullptr || out == nullptr || *text == L'\0') {
        return false;
    }
    wchar_t* end = nullptr;
    errno = 0;
    const double value = std::wcstod(text, &end);
    if (errno != 0 || end == text || *end != L'\0' || !std::isfinite(value)) {
        return false;
    }
    *out = value;
    return true;
}

std::wstring AsciiToWide(const char* text) {
    std::wstring out;
    for (const char* p = text; p != nullptr && *p != '\0'; ++p) {
        out.push_back(static_cast<wchar_t>(static_cast<unsigned char>(*p)));
    }
    return out;
}

bool ReadPointerContent(const std::wstring& path, std::string* out) {
    HANDLE file = CreateFileW(path.c_str(), GENERIC_READ,
                              FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr,
                              OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
                              nullptr);
    if (file == INVALID_HANDLE_VALUE) {
        return false;
    }
    char buffer[256] = {};
    DWORD read = 0;
    const BOOL ok = ReadFile(file, buffer, sizeof(buffer) - 1, &read, nullptr);
    CloseHandle(file);
    if (!ok || read == 0) {
        return false;
    }
    out->assign(buffer, read);
    while (!out->empty() && ((*out)[out->size() - 1] == '\n' || (*out)[out->size() - 1] == '\r')) {
        out->pop_back();
    }
    return true;
}

bool WriteAll(HANDLE file, const void* data, size_t size) {
    const auto* bytes = static_cast<const uint8_t*>(data);
    size_t written = 0;
    while (written < size) {
        DWORD chunk = 0;
        const DWORD toWrite = static_cast<DWORD>((size - written) > 0x10000u ? 0x10000u : (size - written));
        if (!WriteFile(file, bytes + written, toWrite, &chunk, nullptr) || chunk == 0) {
            return false;
        }
        written += chunk;
    }
    return true;
}

bool PublishPointer(const std::wstring& dir, const char* backingName, size_t backingLength,
                    DWORD pid, std::wstring* error) {
    const std::wstring currentPath = dir + L"\\" + AsciiToWide(paw_audio::kShmName) + L".current";
    const std::wstring tempName = AsciiToWide(paw_audio::kShmName) + L".current.tmp." +
                                  std::to_wstring(pid) + L"." + std::to_wstring(GetTickCount64());
    const std::wstring tempPath = dir + L"\\" + tempName;

    HANDLE file = CreateFileW(tempPath.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS,
                              FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT, nullptr);
    if (file == INVALID_HANDLE_VALUE) {
        *error = L"cannot create pointer temp file";
        return false;
    }
    std::string content(backingName, backingLength);
    content.push_back('\n');
    const bool wrote = WriteAll(file, content.data(), content.size());
    FlushFileBuffers(file);
    CloseHandle(file);
    if (!wrote) {
        DeleteFileW(tempPath.c_str());
        *error = L"cannot write pointer temp file";
        return false;
    }
    if (!MoveFileExW(tempPath.c_str(), currentPath.c_str(),
                     MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)) {
        DeleteFileW(tempPath.c_str());
        *error = L"cannot atomically replace pointer file";
        return false;
    }
    return true;
}

bool ParseArgs(int argc, wchar_t** argv, Options* options) {
    for (int i = 1; i < argc; ++i) {
        const wchar_t* arg = argv[i];
        const bool hasValue = (i + 1) < argc;
        if (wcscmp(arg, L"--help") == 0 || wcscmp(arg, L"-h") == 0) {
            options->help = true;
            return true;
        } else if (wcscmp(arg, L"--dir") == 0) {
            if (!hasValue) return false;
            options->dir = argv[++i];
        } else if (wcscmp(arg, L"--seconds") == 0) {
            if (!hasValue || !ParseDouble(argv[++i], &options->seconds) ||
                options->seconds < 0.0 || options->seconds > 86400.0) {
                return false;
            }
        } else if (wcscmp(arg, L"--tone") == 0) {
            if (!hasValue || !ParseDouble(argv[++i], &options->toneHz) || options->toneHz < 0.0 ||
                options->toneHz > 20000.0) {
                return false;
            }
        } else if (wcscmp(arg, L"--amplitude") == 0) {
            uint32_t value = 0;
            if (!hasValue || !ParseU32(argv[++i], &value) || value > 32767u) {
                return false;
            }
            options->amplitude = static_cast<int>(value);
        } else if (wcscmp(arg, L"--capacity") == 0) {
            if (!hasValue || !ParseU32(argv[++i], &options->capacity) ||
                options->capacity < paw_audio::kMinRingCapacityFrames ||
                options->capacity > paw_audio::kMaxRingCapacityFrames) {
                return false;
            }
        } else if (wcscmp(arg, L"--mkdir") == 0) {
            options->mkdir = true;
        } else {
            return false;
        }
    }
    return true;
}

}  // namespace

int wmain(int argc, wchar_t** argv) {
    Options options;
    wchar_t envDir[1024] = {};
    const DWORD envLen = GetEnvironmentVariableW(AsciiToWide(paw_audio::kShmDirEnv).c_str(), envDir,
                                                 static_cast<DWORD>(sizeof(envDir) / sizeof(envDir[0])));
    if (envLen > 0 && envLen < sizeof(envDir) / sizeof(envDir[0])) {
        options.dir = envDir;
    } else {
        if (envLen >= sizeof(envDir) / sizeof(envDir[0])) {
            std::fprintf(stderr, "warning: %s is too long; using the default directory\n",
                         paw_audio::kShmDirEnv);
        }
        options.dir = AsciiToWide(paw_audio::kShmDirDefault);
    }

    if (!ParseArgs(argc, argv, &options)) {
        PrintUsage();
        return 2;
    }
    if (options.help) {
        PrintUsage();
        return 0;
    }
    if (options.dir.empty() || options.dir.size() > 400) {
        std::fprintf(stderr, "error: invalid --dir\n");
        return 2;
    }
    while (options.dir.size() > 1 && (options.dir.back() == L'\\' || options.dir.back() == L'/')) {
        options.dir.pop_back();
    }

    const DWORD dirAttr = GetFileAttributesW(options.dir.c_str());
    if (dirAttr == INVALID_FILE_ATTRIBUTES) {
        if (!options.mkdir) {
            std::fprintf(stderr,
                         "error: directory does not exist. Run install.ps1 (creates the ProgramData "
                         "directory with ACLs) or pass --mkdir for a temp test directory.\n");
            return 1;
        }
        if (!CreateDirectoryW(options.dir.c_str(), nullptr) && GetLastError() != ERROR_ALREADY_EXISTS) {
            std::fprintf(stderr, "error: cannot create directory (win32 %lu)\n", GetLastError());
            return 1;
        }
    } else if ((dirAttr & FILE_ATTRIBUTE_DIRECTORY) == 0) {
        std::fprintf(stderr, "error: --dir is not a directory\n");
        return 1;
    }

    SetConsoleCtrlHandler(ConsoleCtrlHandler, TRUE);

    // Unique backing file: phone_as_webcam_pcm_v1.<pid>.<hex ticks>.<counter>.shm
    const DWORD pid = GetCurrentProcessId();
    const ULONGLONG ticks = static_cast<ULONGLONG>(GetTickCount64());
    char backingName[128] = {};
    size_t backingLength = 0;
    HANDLE file = INVALID_HANDLE_VALUE;
    DWORD lastError = ERROR_SUCCESS;
    for (uint32_t attempt = 0; attempt < 16 && file == INVALID_HANDLE_VALUE; ++attempt) {
        const int len = std::snprintf(backingName, sizeof(backingName), "%s.%lu.%llx.%u.shm",
                                      paw_audio::kShmName, static_cast<unsigned long>(pid),
                                      static_cast<unsigned long long>(ticks), attempt);
        if (len <= 0 || static_cast<size_t>(len) >= sizeof(backingName)) {
            std::fprintf(stderr, "error: backing name overflow\n");
            return 1;
        }
        backingLength = static_cast<size_t>(len);
        if (!paw_audio::ValidateBackingName(backingName, backingLength)) {
            std::fprintf(stderr, "error: generated backing name failed validation\n");
            return 1;
        }
        // Backing path uses only the validated ASCII backing name; the
        // user-supplied directory is joined as a separate path component.
        backingName[backingLength] = '\0';
        const std::wstring candidatePath = options.dir + L"\\" + AsciiToWide(backingName);
        file = CreateFileW(candidatePath.c_str(), GENERIC_READ | GENERIC_WRITE,
                           FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr,
                           CREATE_NEW, FILE_ATTRIBUTE_NORMAL | FILE_FLAG_DELETE_ON_CLOSE, nullptr);
        if (file == INVALID_HANDLE_VALUE) {
            lastError = GetLastError();
            if (lastError != ERROR_FILE_EXISTS) {
                break;
            }
        }
    }
    if (file == INVALID_HANDLE_VALUE) {
        std::fprintf(stderr, "error: cannot create backing file (win32 %lu)\n", lastError);
        return 1;
    }

    const uint64_t totalSize = paw_audio::RequiredViewSize(options.capacity);
    LARGE_INTEGER sizeToSet;
    sizeToSet.QuadPart = static_cast<LONGLONG>(totalSize);
    if (!SetFilePointerEx(file, sizeToSet, nullptr, FILE_BEGIN) || !SetEndOfFile(file)) {
        std::fprintf(stderr, "error: cannot size backing file (win32 %lu)\n", GetLastError());
        CloseHandle(file);
        return 1;
    }

    HANDLE mapping = CreateFileMappingW(file, nullptr, PAGE_READWRITE, 0,
                                        static_cast<DWORD>(totalSize), nullptr);
    if (mapping == nullptr) {
        std::fprintf(stderr, "error: CreateFileMapping failed (win32 %lu)\n", GetLastError());
        CloseHandle(file);
        return 1;
    }
    auto* view = static_cast<uint8_t*>(MapViewOfFile(mapping, FILE_MAP_ALL_ACCESS, 0, 0,
                                                     static_cast<SIZE_T>(totalSize)));
    if (view == nullptr) {
        std::fprintf(stderr, "error: MapViewOfFile failed (win32 %lu)\n", GetLastError());
        CloseHandle(mapping);
        CloseHandle(file);
        return 1;
    }

    std::memset(view, 0, static_cast<size_t>(totalSize));
    paw_audio::InitializeHeader(view, options.capacity);

    std::wstring error;
    if (!PublishPointer(options.dir, backingName, backingLength, pid, &error)) {
        std::fwprintf(stderr, L"error: %ls (win32 %lu)\n", error.c_str(), GetLastError());
        UnmapViewOfFile(view);
        CloseHandle(mapping);
        CloseHandle(file);
        return 1;
    }

    std::printf("publishing %s\n", backingName);
    std::printf("  dir=%ls capacity=%u frames (%.2f s) tone=%.1f Hz amp=%d duration=%.1f s\n",
                options.dir.c_str(), options.capacity,
                static_cast<double>(options.capacity) / paw_audio::kSampleRate, options.toneHz,
                options.amplitude, options.seconds);

    constexpr uint32_t kChunkFrames = 480;  // 10 ms at 48 kHz
    const double twoPi = 6.28318530717958647692;
    const double phaseStep = twoPi * options.toneHz / static_cast<double>(paw_audio::kSampleRate);
    double phase = 0.0;
    uint64_t frameIndex = 0;
    auto nextDeadline = std::chrono::steady_clock::now();
    const auto start = nextDeadline;
    auto nextReport = start + std::chrono::seconds(1);
    const auto endTime =
        options.seconds > 0.0
            ? start + std::chrono::duration_cast<std::chrono::steady_clock::duration>(
                          std::chrono::duration<double>(options.seconds))
            : std::chrono::steady_clock::time_point::max();

    while (!g_stop.load() && std::chrono::steady_clock::now() < endTime) {
        const auto beforeSleep = std::chrono::steady_clock::now();
        if (beforeSleep > nextDeadline + std::chrono::milliseconds(100)) {
            // Fell far behind (suspend/debugger): resync instead of bursting.
            nextDeadline = beforeSleep;
        }
        nextDeadline += std::chrono::milliseconds(10);
        std::this_thread::sleep_until(nextDeadline);

        const uint32_t capacity = options.capacity;
        for (uint32_t i = 0; i < kChunkFrames; ++i) {
            int16_t sample = 0;
            if (options.toneHz > 0.0 && options.amplitude > 0) {
                sample = static_cast<int16_t>(
                    std::lround(std::sin(phase) * static_cast<double>(options.amplitude)));
                phase += phaseStep;
                if (phase >= twoPi) {
                    phase -= twoPi;
                }
            }
            const uint32_t ringIndex = static_cast<uint32_t>((frameIndex + i) % capacity);
            paw_audio::StoreSampleLe(view, paw_audio::kDataOffset +
                                                static_cast<uint64_t>(ringIndex) *
                                                    paw_audio::kBytesPerFrame,
                                     sample);
        }
        const uint64_t nextWrite = frameIndex + kChunkFrames;
        // Release-store only after all samples of the block are in the ring.
        paw_audio::StoreU64Release(view, paw_audio::kOffWriteFrame, nextWrite);
        frameIndex = nextWrite;

        const auto now = std::chrono::steady_clock::now();
        if (now >= nextReport) {
            std::printf("published %llu frames (%.1f s)\n",
                        static_cast<unsigned long long>(frameIndex),
                        static_cast<double>(frameIndex) / paw_audio::kSampleRate);
            std::fflush(stdout);
            nextReport += std::chrono::seconds(1);
        }
    }

    // Graceful stop: mark inactive, then remove the pointer only if it still
    // names our backing file (a newer publisher may have replaced it).
    paw_audio::StoreU32Relaxed(view, paw_audio::kOffState, paw_audio::kStateInactive);
    paw_audio::StoreU64Release(view, paw_audio::kOffWriteFrame, frameIndex);

    const std::wstring currentPath =
        options.dir + L"\\" + AsciiToWide(paw_audio::kShmName) + L".current";
    std::string current;
    if (ReadPointerContent(currentPath, &current) && current == std::string(backingName, backingLength)) {
        DeleteFileW(currentPath.c_str());
    }

    std::printf("stopped after %llu frames (%.2f s)\n", static_cast<unsigned long long>(frameIndex),
                static_cast<double>(frameIndex) / paw_audio::kSampleRate);

    UnmapViewOfFile(view);
    CloseHandle(mapping);
    CloseHandle(file);  // FILE_FLAG_DELETE_ON_CLOSE removes the backing file when unshared
    return 0;
}
