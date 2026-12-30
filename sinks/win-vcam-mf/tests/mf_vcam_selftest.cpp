// In-process self-test for phone_as_webcam_mf_vcam.dll. Loads the built DLL
// directly (no COM registration, no admin, no FrameServer) and drives the
// media source through IMFActivate -> IMFMediaSourceEx -> IMFMediaStream2,
// using a synthetic cross-session file-backed SHM publisher.
//
//   mf-vcam-selftest [path-to-phone_as_webcam_mf_vcam.dll]
#include <windows.h>
#include <initguid.h>

#include <ks.h>
#include <ksproxy.h>
#include <ksmedia.h>
#include <mfapi.h>
#include <mferror.h>
#include <mfidl.h>
#include <mfobjects.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <string>
#include <thread>
#include <vector>

#include "mf_ids.h"

namespace {

using DllGetClassObjectFn = HRESULT(STDAPICALLTYPE*)(REFCLSID, REFIID, LPVOID*);

void Print(const wchar_t* format, ...) {
    wchar_t buffer[2048] = {};
    va_list args;
    va_start(args, format);
    _vsnwprintf_s(buffer, _countof(buffer), _TRUNCATE, format, args);
    va_end(args);
    const int needed = WideCharToMultiByte(CP_UTF8, 0, buffer, -1, nullptr, 0, nullptr, nullptr);
    if (needed > 0) {
        std::string utf8(static_cast<size_t>(needed - 1), '\0');
        WideCharToMultiByte(CP_UTF8, 0, buffer, -1, utf8.data(), needed, nullptr, nullptr);
        std::fputs(utf8.c_str(), stdout);
        std::fputc('\n', stdout);
        std::fflush(stdout);
    }
}

#define CHECK(cond)                                                                        \
    do {                                                                                   \
        if (!(cond)) {                                                                     \
            Print(L"FAIL %s:%d: %s", __FILEW__, __LINE__, L#cond);                         \
            return 1;                                                                      \
        }                                                                                  \
    } while (0)

#define CHECK_HR(expr)                                                                     \
    do {                                                                                   \
        const HRESULT hr_ = (expr);                                                        \
        if (FAILED(hr_)) {                                                                 \
            Print(L"FAIL %s:%d: %s -> 0x%08X", __FILEW__, __LINE__, L#expr,                \
                  static_cast<unsigned>(hr_));                                             \
            return 1;                                                                      \
        }                                                                                  \
    } while (0)

constexpr uint32_t kMagic = 0x49524E46u;
constexpr uint32_t kVersion = 1u;
constexpr uint32_t kSlotCount = 3u;
constexpr size_t kHeaderSize = 64u;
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
constexpr uint32_t kInitialState = (1u << 2) | 2u;

uint32_t Pack(uint32_t m, uint32_t r) { return ((m & 3u) << 2) | (r & 3u); }

template <typename T>
T LoadAtomic(const uint8_t* base, size_t offset, std::memory_order order) {
    auto* ptr = reinterpret_cast<T*>(const_cast<uint8_t*>(base) + offset);
    std::atomic_ref<T> ref(*ptr);
    return ref.load(order);
}
template <typename T>
void StoreAtomic(uint8_t* base, size_t offset, T value, std::memory_order order) {
    auto* ptr = reinterpret_cast<T*>(base + offset);
    std::atomic_ref<T> ref(*ptr);
    ref.store(value, order);
}
bool CasU32(uint8_t* base, size_t offset, uint32_t expected, uint32_t desired) {
    auto* ptr = reinterpret_cast<uint32_t*>(base + offset);
    std::atomic_ref<uint32_t> ref(*ptr);
    return ref.compare_exchange_strong(expected, desired, std::memory_order_seq_cst,
                                       std::memory_order_seq_cst);
}

void SetEnv(const wchar_t* name, const std::wstring& value) {
    SetEnvironmentVariableW(name, value.c_str());
}

struct TempDir {
    std::wstring path;
    ~TempDir() {
        if (path.empty()) return;
        WIN32_FIND_DATAW fd = {};
        HANDLE find = FindFirstFileW((path + L"\\*").c_str(), &fd);
        if (find != INVALID_HANDLE_VALUE) {
            do {
                if (wcscmp(fd.cFileName, L".") == 0 || wcscmp(fd.cFileName, L"..") == 0) continue;
                DeleteFileW((path + L"\\" + fd.cFileName).c_str());
            } while (FindNextFileW(find, &fd));
            FindClose(find);
        }
        RemoveDirectoryW(path.c_str());
    }
};

class TestPublisher {
public:
    ~TestPublisher() { Close(); }

    bool Create(const std::wstring& dir, const std::wstring& name, uint32_t width, uint32_t height) {
        Close();
        dir_ = dir;
        name_ = name;
        width_ = width;
        height_ = height;
        slotSize_ = width * height * 3 / 2;
        slotStride_ = (slotSize_ + 63u) & ~63u;
        size_ = kHeaderSize + static_cast<size_t>(slotStride_) * kSlotCount;
        const uint32_t counter = counter_.fetch_add(1);
        wchar_t nameBuffer[128] = {};
        swprintf_s(nameBuffer, L"%s.%lu.%x.%u.shm", name.c_str(), GetCurrentProcessId(), counter, counter);
        backingName_ = nameBuffer;
        const std::wstring backingPath = dir_ + L"\\" + backingName_;
        file_ = CreateFileW(backingPath.c_str(), GENERIC_READ | GENERIC_WRITE,
                            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, CREATE_NEW,
                            FILE_ATTRIBUTE_NORMAL, nullptr);
        if (file_ == INVALID_HANDLE_VALUE) return false;
        LARGE_INTEGER size = {};
        size.QuadPart = static_cast<LONGLONG>(size_);
        if (!SetFilePointerEx(file_, size, nullptr, FILE_BEGIN) || !SetEndOfFile(file_)) return false;
        mapping_ = CreateFileMappingW(file_, nullptr, PAGE_READWRITE, 0, 0, nullptr);
        if (mapping_ == nullptr) return false;
        view_ = static_cast<uint8_t*>(MapViewOfFile(mapping_, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, 0));
        if (view_ == nullptr) return false;

        StoreAtomic<uint32_t>(view_, kOffVersion, kVersion, std::memory_order_relaxed);
        StoreAtomic<uint32_t>(view_, kOffWidth, width, std::memory_order_relaxed);
        StoreAtomic<uint32_t>(view_, kOffHeight, height, std::memory_order_relaxed);
        StoreAtomic<uint32_t>(view_, kOffPixelFormat, 0, std::memory_order_relaxed);
        StoreAtomic<uint32_t>(view_, kOffSlotCount, kSlotCount, std::memory_order_relaxed);
        StoreAtomic<uint32_t>(view_, kOffSlotSize, slotSize_, std::memory_order_relaxed);
        StoreAtomic<uint32_t>(view_, kOffSlotStride, slotStride_, std::memory_order_relaxed);
        StoreAtomic<uint32_t>(view_, kOffSlotsOffset, static_cast<uint32_t>(kHeaderSize), std::memory_order_relaxed);
        StoreAtomic<uint32_t>(view_, kOffState, kInitialState, std::memory_order_relaxed);
        for (uint32_t i = 0; i < kSlotCount; ++i) {
            StoreAtomic<uint32_t>(view_, kOffSlotSeqBase + i * 4, 0, std::memory_order_relaxed);
        }
        StoreAtomic<uint32_t>(view_, kOffMagic, kMagic, std::memory_order_release);
        seq_ = 0;
        writeSlot_ = 0;

        const std::wstring pointerPath = dir_ + L"\\" + name_ + L".current";
        const std::wstring tmpPath = pointerPath + L".tmp";
        {
            std::string ascii;
            for (wchar_t ch : backingName_) ascii.push_back(static_cast<char>(ch));
            ascii.push_back('\n');
            HANDLE pointer = CreateFileW(tmpPath.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS,
                                         FILE_ATTRIBUTE_NORMAL, nullptr);
            if (pointer == INVALID_HANDLE_VALUE) return false;
            DWORD written = 0;
            WriteFile(pointer, ascii.data(), static_cast<DWORD>(ascii.size()), &written, nullptr);
            CloseHandle(pointer);
        }
        if (!MoveFileExW(tmpPath.c_str(), pointerPath.c_str(), MOVEFILE_REPLACE_EXISTING)) return false;
        return true;
    }

    bool PublishQuadrants(uint8_t tl, uint8_t tr, uint8_t bl, uint8_t br, uint8_t uvValue) {
        if (view_ == nullptr) return false;
        std::vector<uint8_t> frame(slotSize_);
        for (uint32_t y = 0; y < height_; ++y) {
            for (uint32_t x = 0; x < width_; ++x) {
                const bool right = x >= width_ / 2;
                const bool bottom = y >= height_ / 2;
                uint8_t value = tl;
                if (!right && !bottom) value = tl;
                else if (right && !bottom) value = tr;
                else if (!right && bottom) value = bl;
                else value = br;
                frame[static_cast<size_t>(y) * width_ + x] = value;
            }
        }
        std::memset(frame.data() + static_cast<size_t>(width_) * height_, uvValue,
                    static_cast<size_t>(width_) * height_ / 2);
        const uint32_t slot = writeSlot_;
        std::memcpy(view_ + kHeaderSize + static_cast<size_t>(slot) * slotStride_, frame.data(), slotSize_);
        const uint32_t publishedSeq = seq_ == 0xFFFFFFFFu ? 1 : seq_ + 1;
        StoreAtomic<uint32_t>(view_, kOffSlotSeqBase + slot * 4, publishedSeq, std::memory_order_release);
        for (;;) {
            const uint32_t state = LoadAtomic<uint32_t>(view_, kOffState, std::memory_order_seq_cst);
            const uint32_t middle = (state >> 2) & 3u;
            const uint32_t reader = state & 3u;
            if (!CasU32(view_, kOffState, state, Pack(slot, reader))) continue;
            seq_ = publishedSeq;
            writeSlot_ = middle;
            return true;
        }
    }

    void Close() {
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
        if (!dir_.empty() && !name_.empty()) {
            const std::wstring pointerPath = dir_ + L"\\" + name_ + L".current";
            HANDLE pointer = CreateFileW(pointerPath.c_str(), GENERIC_READ,
                                         FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr,
                                         OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
            if (pointer != INVALID_HANDLE_VALUE) {
                char buffer[256] = {};
                DWORD read = 0;
                if (ReadFile(pointer, buffer, sizeof(buffer) - 1, &read, nullptr)) {
                    std::wstring content;
                    for (DWORD i = 0; i < read && buffer[i] != '\r' && buffer[i] != '\n'; ++i) {
                        content.push_back(static_cast<wchar_t>(buffer[i]));
                    }
                    if (content == backingName_) {
                        DeleteFileW(pointerPath.c_str());
                    }
                }
                CloseHandle(pointer);
            }
            if (!backingName_.empty()) {
                DeleteFileW((dir_ + L"\\" + backingName_).c_str());
            }
        }
        backingName_.clear();
    }

    const std::wstring& backingName() const { return backingName_; }

private:
    static inline std::atomic<uint32_t> counter_{1};
    std::wstring dir_;
    std::wstring name_;
    std::wstring backingName_;
    HANDLE file_ = INVALID_HANDLE_VALUE;
    HANDLE mapping_ = nullptr;
    uint8_t* view_ = nullptr;
    uint32_t width_ = 0;
    uint32_t height_ = 0;
    uint32_t slotSize_ = 0;
    uint32_t slotStride_ = 0;
    size_t size_ = 0;
    uint32_t seq_ = 0;
    uint32_t writeSlot_ = 0;
};

struct ExtractedFrame {
    uint32_t width = 0;
    uint32_t height = 0;
    std::vector<uint8_t> nv12;

    double MeanY() const {
        double sum = 0;
        const size_t ySize = static_cast<size_t>(width) * height;
        for (size_t i = 0; i < ySize; ++i) sum += nv12[i];
        return sum / static_cast<double>(ySize);
    }
    uint8_t Y(uint32_t x, uint32_t y) const { return nv12[static_cast<size_t>(y) * width + x]; }
    double MeanUv() const {
        const size_t ySize = static_cast<size_t>(width) * height;
        const size_t uvSize = ySize / 2;
        double sum = 0;
        for (size_t i = 0; i < uvSize; ++i) sum += nv12[ySize + i];
        return sum / static_cast<double>(uvSize);
    }
};

bool ExtractFrame(IMFSample* sample, uint32_t width, uint32_t height, ExtractedFrame* out) {
    IMFMediaBuffer* buffer = nullptr;
    if (sample == nullptr || FAILED(sample->GetBufferByIndex(0, &buffer)) || buffer == nullptr) return false;
    bool ok = false;
    IMF2DBuffer2* buffer2d2 = nullptr;
    if (SUCCEEDED(buffer->QueryInterface(IID_PPV_ARGS(&buffer2d2)))) {
        BYTE* scanline0 = nullptr;
        LONG pitch = 0;
        BYTE* bufferStart = nullptr;
        DWORD bufferLength = 0;
        if (SUCCEEDED(buffer2d2->Lock2DSize(MF2DBuffer_LockFlags_Read, &scanline0, &pitch, &bufferStart,
                                            &bufferLength)) &&
            scanline0 != nullptr && pitch >= static_cast<LONG>(width) &&
            (bufferLength == 0 ||
             bufferLength >= static_cast<DWORD>(pitch) * (height + height / 2))) {
            out->width = width;
            out->height = height;
            out->nv12.assign(static_cast<size_t>(width) * height * 3 / 2, 0);
            for (uint32_t y = 0; y < height; ++y) {
                std::memcpy(out->nv12.data() + static_cast<size_t>(y) * width, scanline0 + pitch * y, width);
            }
            const BYTE* uvSrc = scanline0 + static_cast<size_t>(pitch) * height;
            BYTE* uvDst = out->nv12.data() + static_cast<size_t>(width) * height;
            for (uint32_t y = 0; y < height / 2; ++y) {
                std::memcpy(uvDst + static_cast<size_t>(y) * width, uvSrc + static_cast<size_t>(pitch) * y, width);
            }
            ok = true;
            buffer2d2->Unlock2D();
        }
        buffer2d2->Release();
    }
    buffer->Release();
    return ok;
}

HRESULT ReadSampleFrame(IMFMediaStream2* stream, uint32_t width, uint32_t height, IUnknown* token,
                        ExtractedFrame* frame) {
    HRESULT hr = stream->RequestSample(token);
    if (FAILED(hr)) return hr;
    IMFMediaEvent* event = nullptr;
    hr = stream->GetEvent(0, &event);
    if (FAILED(hr)) return hr;
    MediaEventType type = MEUnknown;
    event->GetType(&type);
    if (type != MEMediaSample) {
        event->Release();
        return E_UNEXPECTED;
    }
    PROPVARIANT value;
    PropVariantInit(&value);
    hr = event->GetValue(&value);
    event->Release();
    if (FAILED(hr)) return hr;
    IMFSample* sample = nullptr;
    if (value.vt == VT_UNKNOWN && value.punkVal != nullptr) {
        hr = value.punkVal->QueryInterface(IID_PPV_ARGS(&sample));
    } else {
        hr = E_UNEXPECTED;
    }
    PropVariantClear(&value);
    if (FAILED(hr) || sample == nullptr) return FAILED(hr) ? hr : E_UNEXPECTED;
    const bool ok = ExtractFrame(sample, width, height, frame);
    if (token != nullptr) {
        IUnknown* tokenOut = nullptr;
        const HRESULT tokenHr = sample->GetUnknown(MFSampleExtension_Token, IID_PPV_ARGS(&tokenOut));
        const bool same = SUCCEEDED(tokenHr) && tokenOut == token;
        if (tokenOut != nullptr) {
            tokenOut->Release();
        }
        if (!same) {
            sample->Release();
            return E_UNEXPECTED;
        }
    }
    sample->Release();
    return ok ? S_OK : E_UNEXPECTED;
}

bool PullEvent(IMFMediaEventGenerator* generator, MediaEventType expected, IUnknown** extendedUnknown = nullptr) {
    IMFMediaEvent* event = nullptr;
    if (FAILED(generator->GetEvent(0, &event)) || event == nullptr) return false;
    MediaEventType type = MEUnknown;
    event->GetType(&type);
    if (type != expected) {
        Print(L"event mismatch: got %d expected %d", static_cast<int>(type), static_cast<int>(expected));
        event->Release();
        return false;
    }
    if (extendedUnknown != nullptr) {
        PROPVARIANT value;
        PropVariantInit(&value);
        if (SUCCEEDED(event->GetValue(&value)) && value.vt == VT_UNKNOWN && value.punkVal != nullptr) {
            value.punkVal->AddRef();
            *extendedUnknown = value.punkVal;
        }
        PropVariantClear(&value);
    }
    event->Release();
    return true;
}

IMFMediaType* FindMediaType(IMFStreamDescriptor* descriptor, uint32_t width, uint32_t height) {
    IMFMediaTypeHandler* handler = nullptr;
    if (FAILED(descriptor->GetMediaTypeHandler(&handler)) || handler == nullptr) return nullptr;
    IMFMediaType* found = nullptr;
    for (DWORD i = 0;; ++i) {
        IMFMediaType* type = nullptr;
        if (FAILED(handler->GetMediaTypeByIndex(i, &type))) break;
        UINT32 w = 0, h = 0;
        MFGetAttributeSize(type, MF_MT_FRAME_SIZE, &w, &h);
        if (w == width && h == height && found == nullptr) {
            found = type;
        } else {
            type->Release();
        }
    }
    handler->Release();
    return found;
}

bool WaitForLiveFrame(IMFMediaStream2* stream, uint32_t width, uint32_t height, double minMeanY,
                      ExtractedFrame* last) {
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(3);
    while (std::chrono::steady_clock::now() < deadline) {
        ExtractedFrame frame;
        if (SUCCEEDED(ReadSampleFrame(stream, width, height, nullptr, &frame))) {
            *last = frame;
            if (frame.MeanY() >= minMeanY) return true;
        }
        Sleep(50);
    }
    return false;
}

}  // namespace

int wmain(int argc, wchar_t** argv) {
    SetConsoleOutputCP(CP_UTF8);
    const HRESULT co = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    (void)co;
    HRESULT hr = MFStartup(MF_VERSION);
    CHECK_HR(hr);

    std::wstring dllPath;
    if (argc >= 2) {
        dllPath = argv[1];
    } else {
        std::wstring exePath(32768, L'\0');
        const DWORD length = GetModuleFileNameW(nullptr, exePath.data(), static_cast<DWORD>(exePath.size()));
        exePath.resize(length);
        const size_t slash = exePath.find_last_of(L"\\/");
        dllPath = (slash == std::wstring::npos ? std::wstring() : exePath.substr(0, slash)) +
                  L"\\phone_as_webcam_mf_vcam.dll";
    }
    HMODULE dll = LoadLibraryW(dllPath.c_str());
    CHECK(dll != nullptr);
    auto getClassObject =
        reinterpret_cast<DllGetClassObjectFn>(reinterpret_cast<void*>(GetProcAddress(dll, "DllGetClassObject")));
    CHECK(getClassObject != nullptr);

    wchar_t tempPath[MAX_PATH] = {};
    GetTempPathW(MAX_PATH, tempPath);
    TempDir tempDir;
    tempDir.path = std::wstring(tempPath) + L"phone-as-webcam-mf-selftest-" + std::to_wstring(GetCurrentProcessId());
    CHECK(CreateDirectoryW(tempDir.path.c_str(), nullptr) != FALSE);
    const std::wstring shmName = L"mf_selftest";
    SetEnv(vcam_mf::kCrossShmDirEnv, tempDir.path);
    SetEnv(vcam_mf::kShmNameEnv, shmName);

    IClassFactory* factory = nullptr;
    CHECK_HR(getClassObject(vcam_mf::kClsidSource, IID_IClassFactory, reinterpret_cast<void**>(&factory)));
    CHECK(factory != nullptr);
    IMFActivate* activate = nullptr;
    CHECK_HR(factory->CreateInstance(nullptr, IID_IMFActivate, reinterpret_cast<void**>(&activate)));
    CHECK(activate != nullptr);
    factory->Release();

    IMFMediaSourceEx* source = nullptr;
    CHECK_HR(activate->ActivateObject(IID_IMFMediaSourceEx, reinterpret_cast<void**>(&source)));
    CHECK(source != nullptr);

    IMFGetService* getService = nullptr;
    CHECK_HR(source->QueryInterface(IID_PPV_ARGS(&getService)));
    LPVOID serviceObject = nullptr;
    CHECK(getService->GetService(MF_MEDIASOURCE_SERVICE, IID_IUnknown, &serviceObject) == MF_E_UNSUPPORTED_SERVICE);
    CHECK(serviceObject == nullptr);
    getService->Release();

    IKsControl* ks = nullptr;
    CHECK_HR(source->QueryInterface(IID_PPV_ARGS(&ks)));
    ULONG bytesReturned = 123;
    KSPROPERTY property = {};
    CHECK(ks->KsProperty(&property, sizeof(property), nullptr, 0, &bytesReturned) ==
          HRESULT_FROM_WIN32(ERROR_SET_NOT_FOUND));
    CHECK(bytesReturned == 0);
    ks->Release();

    CHECK(source->SetD3DManager(nullptr) == E_NOTIMPL);

    DWORD characteristics = 0;
    CHECK_HR(source->GetCharacteristics(&characteristics));
    CHECK((characteristics & MFMEDIASOURCE_IS_LIVE) != 0);

    IMFAttributes* sourceAttributes = nullptr;
    CHECK_HR(source->GetSourceAttributes(&sourceAttributes));
    IUnknown* profileCollection = nullptr;
    CHECK_HR(sourceAttributes->GetUnknown(MF_DEVICEMFT_SENSORPROFILE_COLLECTION, IID_IUnknown, reinterpret_cast<void**>(&profileCollection)));
    CHECK(profileCollection != nullptr);
    profileCollection->Release();
    sourceAttributes->Release();

    IMFAttributes* streamAttributes = nullptr;
    CHECK_HR(source->GetStreamAttributes(0, &streamAttributes));
    GUID category = GUID_NULL;
    UINT32 streamIdAttr = 99;
    CHECK_HR(streamAttributes->GetGUID(MF_DEVICESTREAM_STREAM_CATEGORY, &category));
    CHECK(category == PINNAME_VIDEO_CAPTURE);
    CHECK_HR(streamAttributes->GetUINT32(MF_DEVICESTREAM_STREAM_ID, &streamIdAttr));
    CHECK(streamIdAttr == 0);
    streamAttributes->Release();
    CHECK(source->GetStreamAttributes(1, &streamAttributes) == MF_E_INVALIDSTREAMNUMBER);

    IMFSampleAllocatorControl* allocatorControl = nullptr;
    CHECK_HR(source->QueryInterface(IID_PPV_ARGS(&allocatorControl)));
    DWORD inputId = 99;
    MFSampleAllocatorUsage usage = MFSampleAllocatorUsage_DoesNotAllocate;
    CHECK_HR(allocatorControl->GetAllocatorUsage(0, &inputId, &usage));
    CHECK(inputId == 0);
    CHECK(usage == MFSampleAllocatorUsage_UsesProvidedAllocator);
    CHECK(allocatorControl->SetDefaultAllocator(1, nullptr) == MF_E_INVALIDSTREAMNUMBER);
    CHECK_HR(allocatorControl->SetDefaultAllocator(0, nullptr));

    // --- First streaming session at 640x480 (scaled from 1280x720 black) ---
    IMFPresentationDescriptor* pd = nullptr;
    CHECK_HR(source->CreatePresentationDescriptor(&pd));
    DWORD pdCount = 0;
    CHECK_HR(pd->GetStreamDescriptorCount(&pdCount));
    CHECK(pdCount == 1);
    BOOL selected = FALSE;
    IMFStreamDescriptor* sd = nullptr;
    CHECK_HR(pd->GetStreamDescriptorByIndex(0, &selected, &sd));
    IMFMediaTypeHandler* handler = nullptr;
    CHECK_HR(sd->GetMediaTypeHandler(&handler));
    DWORD typeCount = 0;
    CHECK_HR(handler->GetMediaTypeCount(&typeCount));
    CHECK(typeCount == 5);
    IMFMediaType* type640 = FindMediaType(sd, 640, 480);
    CHECK(type640 != nullptr);
    CHECK_HR(handler->SetCurrentMediaType(type640));
    type640->Release();
    handler->Release();
    sd->Release();
    CHECK_HR(pd->SelectStream(0));

    PROPVARIANT startPos;
    PropVariantInit(&startPos);
    CHECK_HR(source->Start(pd, nullptr, &startPos));
    IUnknown* streamUnknown = nullptr;
    CHECK(PullEvent(source, MENewStream, &streamUnknown));
    CHECK(streamUnknown != nullptr);
    IMFMediaStream2* stream = nullptr;
    CHECK_HR(streamUnknown->QueryInterface(IID_PPV_ARGS(&stream)));
    streamUnknown->Release();
    CHECK(PullEvent(source, MESourceStarted));
    CHECK(PullEvent(stream, MEStreamStarted));
    MF_STREAM_STATE streamState = MF_STREAM_STATE_STOPPED;
    CHECK_HR(stream->GetStreamState(&streamState));
    CHECK(streamState == MF_STREAM_STATE_RUNNING);

    ExtractedFrame frame;
    CHECK_HR(ReadSampleFrame(stream, 640, 480, nullptr, &frame));
    Print(L"black frame 640x480: meanY=%.2f meanUV=%.2f", frame.MeanY(), frame.MeanUv());
    CHECK(frame.MeanY() >= 15.0 && frame.MeanY() <= 17.0);
    CHECK(frame.MeanUv() >= 127.0 && frame.MeanUv() <= 129.0);

    // --- Live synthetic publisher ---
    TestPublisher publisher;
    CHECK(publisher.Create(tempDir.path, shmName, 1280, 720));
    CHECK(publisher.PublishQuadrants(50, 100, 150, 200, 120));
    CHECK(WaitForLiveFrame(stream, 640, 480, 30.0, &frame));
    Print(L"live frame 640x480: meanY=%.2f meanUV=%.2f TL=%u TR=%u BL=%u BR=%u", frame.MeanY(), frame.MeanUv(),
          frame.Y(160, 120), frame.Y(480, 120), frame.Y(160, 360), frame.Y(480, 360));
    CHECK(std::abs(static_cast<int>(frame.Y(160, 120)) - 50) <= 3);
    CHECK(std::abs(static_cast<int>(frame.Y(480, 120)) - 100) <= 3);
    CHECK(std::abs(static_cast<int>(frame.Y(160, 360)) - 150) <= 3);
    CHECK(std::abs(static_cast<int>(frame.Y(480, 360)) - 200) <= 3);
    CHECK(std::abs(frame.MeanUv() - 120.0) <= 2.0);

    // Token propagation + updated content.
    CHECK(publisher.PublishQuadrants(70, 70, 70, 70, 200));
    bool got70 = false;
    const auto tokenDeadline = std::chrono::steady_clock::now() + std::chrono::seconds(2);
    while (std::chrono::steady_clock::now() < tokenDeadline) {
        CHECK_HR(ReadSampleFrame(stream, 640, 480, stream, &frame));
        if (std::abs(frame.MeanY() - 70.0) <= 2.0) {
            got70 = true;
            break;
        }
        Sleep(20);
    }
    CHECK(got70);
    CHECK(std::abs(frame.MeanUv() - 200.0) <= 2.0);

    // FrameServer can pause a live source when a consumer stops reading; pause
    // must succeed and a subsequent Start() must resume cleanly.
    CHECK_HR(source->Pause());
    CHECK(PullEvent(source, MESourcePaused));
    MF_STREAM_STATE pausedState = MF_STREAM_STATE_STOPPED;
    CHECK_HR(stream->GetStreamState(&pausedState));
    CHECK(pausedState == MF_STREAM_STATE_PAUSED);
    CHECK(stream->RequestSample(nullptr) == MF_E_MEDIA_SOURCE_WRONGSTATE);
    CHECK_HR(source->Start(pd, nullptr, &startPos));
    CHECK(PullEvent(source, MENewStream));
    CHECK(PullEvent(source, MESourceStarted));
    CHECK(PullEvent(stream, MEStreamStarted));

    // FrameServer can also reuse the same source instance for a new client
    // without an explicit Stop() from the previous consumer; Start() while
    // already running must restart the stream instead of failing with
    // MF_E_INVALID_STATE_TRANSITION.
    CHECK_HR(source->Start(pd, nullptr, &startPos));
    CHECK(PullEvent(source, MENewStream));
    CHECK(PullEvent(source, MESourceStarted));
    CHECK(PullEvent(stream, MEStreamStarted));
    MF_STREAM_STATE runningState = MF_STREAM_STATE_STOPPED;
    CHECK_HR(stream->GetStreamState(&runningState));
    CHECK(runningState == MF_STREAM_STATE_RUNNING);
    bool reopened70 = false;
    const auto reopenFrameDeadline = std::chrono::steady_clock::now() + std::chrono::seconds(2);
    while (std::chrono::steady_clock::now() < reopenFrameDeadline) {
        CHECK_HR(ReadSampleFrame(stream, 640, 480, nullptr, &frame));
        if (std::abs(frame.MeanY() - 70.0) <= 3.0 && std::abs(frame.MeanUv() - 200.0) <= 3.0) {
            reopened70 = true;
            break;
        }
        Sleep(20);
    }
    CHECK(reopened70);

    // A paused stream must reject allocator exchange (guards the active
    // allocator against release while still referenced).
    CHECK_HR(stream->SetStreamState(MF_STREAM_STATE_PAUSED));
    CHECK(allocatorControl->SetDefaultAllocator(0, nullptr) == MF_E_INVALIDREQUEST);
    CHECK_HR(stream->SetStreamState(MF_STREAM_STATE_RUNNING));

    // --- Stop releases the reader lock ---
    CHECK_HR(source->Stop());
    CHECK(PullEvent(stream, MEStreamStopped));
    CHECK(PullEvent(source, MESourceStopped));
    CHECK(stream->RequestSample(nullptr) == MF_E_MEDIA_SOURCE_WRONGSTATE);
    CHECK_HR(stream->GetStreamState(&streamState));
    CHECK(streamState == MF_STREAM_STATE_STOPPED);
    {
        const std::wstring lockPath = tempDir.path + L"\\" + shmName + L".lock";
        HANDLE lock = CreateFileW(lockPath.c_str(), GENERIC_READ | GENERIC_WRITE,
                                  FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_ALWAYS,
                                  FILE_ATTRIBUTE_NORMAL, nullptr);
        CHECK(lock != INVALID_HANDLE_VALUE);
        OVERLAPPED ov = {};
        CHECK(LockFileEx(lock, LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, 0xFFFFFFFFu, 0xFFFFFFFFu,
                         &ov) != FALSE);
        UnlockFileEx(lock, 0, 0xFFFFFFFFu, 0xFFFFFFFFu, &ov);
        CloseHandle(lock);
    }
    // --- Restart at 1280x720 (live frame already published) ---
    pd->Release();
    CHECK_HR(source->CreatePresentationDescriptor(&pd));
    CHECK_HR(pd->GetStreamDescriptorByIndex(0, &selected, &sd));
    CHECK_HR(sd->GetMediaTypeHandler(&handler));
    IMFMediaType* type720 = FindMediaType(sd, 1280, 720);
    CHECK(type720 != nullptr);
    CHECK_HR(handler->SetCurrentMediaType(type720));
    type720->Release();
    handler->Release();
    sd->Release();
    CHECK_HR(pd->SelectStream(0));
    CHECK_HR(source->Start(pd, nullptr, &startPos));
    CHECK(PullEvent(source, MENewStream));
    CHECK(PullEvent(source, MESourceStarted));
    CHECK(PullEvent(stream, MEStreamStarted));
    // The first sample after reconnect may be the older middle slot (triple
    // buffer reconnect semantics); poll until the current live frame arrives.
    bool restarted70 = false;
    const auto restartFrameDeadline = std::chrono::steady_clock::now() + std::chrono::seconds(2);
    while (std::chrono::steady_clock::now() < restartFrameDeadline) {
        CHECK_HR(ReadSampleFrame(stream, 1280, 720, nullptr, &frame));
        if (std::abs(frame.MeanY() - 70.0) <= 2.0 && std::abs(frame.MeanUv() - 200.0) <= 2.0) {
            restarted70 = true;
            break;
        }
        Sleep(30);
    }
    CHECK(restarted70);

    // --- Host restart: new backing file + pointer; reader follows ---
    TestPublisher publisher2;
    CHECK(publisher2.Create(tempDir.path, shmName, 640, 360));
    CHECK(publisher2.PublishQuadrants(90, 90, 90, 90, 140));
    publisher.Close();
    bool got90 = false;
    const auto restartDeadline = std::chrono::steady_clock::now() + std::chrono::seconds(3);
    while (std::chrono::steady_clock::now() < restartDeadline) {
        CHECK_HR(ReadSampleFrame(stream, 1280, 720, nullptr, &frame));
        if (std::abs(frame.MeanY() - 90.0) <= 2.0) {
            got90 = true;
            break;
        }
        Sleep(50);
    }
    CHECK(got90);
    CHECK(std::abs(frame.MeanUv() - 140.0) <= 2.0);

    // --- Shutdown unblocks a thread waiting in GetEvent ---
    std::atomic<HRESULT> blockedResult{S_OK};
    std::thread waiter([&]() {
        IMFMediaEvent* event = nullptr;
        const HRESULT waitHr = stream->GetEvent(0, &event);
        if (event != nullptr) event->Release();
        blockedResult.store(waitHr);
    });
    Sleep(120);
    CHECK_HR(source->Shutdown());
    waiter.join();
    CHECK(blockedResult.load() == MF_E_SHUTDOWN);
    CHECK(stream->RequestSample(nullptr) == MF_E_SHUTDOWN);

    Print(L"selftest: PASS");
    stream->Release();
    allocatorControl->Release();
    pd->Release();
    activate->Release();
    source->Release();
    publisher2.Close();
    FreeLibrary(dll);
    MFShutdown();
    CoUninitialize();
    return 0;
}
