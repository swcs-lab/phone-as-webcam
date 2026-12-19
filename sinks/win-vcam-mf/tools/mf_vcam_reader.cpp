// End-to-end reader for the registered Media Foundation virtual camera. Opens
// the camera through MFEnumDeviceSources + IMFActivate::ActivateObject +
// MFCreateSourceReaderFromMediaSource (the same media-source path Chromium
// uses), reads samples for a few seconds, and reports frame/luma statistics.
//
//   mf-vcam-reader [--name substr] [--seconds N] [--min-frames N] [--allow-black]
#include <windows.h>
#include <mfapi.h>
#include <mferror.h>
#include <mfidl.h>
#include <mfobjects.h>
#include <mfreadwrite.h>

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <vector>

namespace {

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

struct FrameStats {
    double meanY = 0.0;
    uint8_t minY = 255;
    uint8_t maxY = 0;
    uint64_t hash = 1469598103934665603ull;
    bool valid = false;
};

FrameStats ComputeStatsFromContiguous(IMFSample* sample, uint32_t width, uint32_t height) {
    FrameStats stats;
    IMFMediaBuffer* buffer = nullptr;
    if (sample == nullptr || FAILED(sample->ConvertToContiguousBuffer(&buffer)) || buffer == nullptr) {
        return stats;
    }
    BYTE* data = nullptr;
    DWORD maxLength = 0;
    DWORD currentLength = 0;
    if (SUCCEEDED(buffer->Lock(&data, &maxLength, &currentLength)) && data != nullptr) {
        const size_t ySize = static_cast<size_t>(width) * height;
        if (currentLength >= ySize && ySize > 0) {
            double sum = 0.0;
            uint8_t minY = 255;
            uint8_t maxY = 0;
            uint64_t hash = 1469598103934665603ull;
            for (size_t i = 0; i < ySize; ++i) {
                const uint8_t y = data[i];
                sum += y;
                minY = std::min(minY, y);
                maxY = std::max(maxY, y);
                if ((i & 0x3F) == 0) {
                    hash ^= y;
                    hash *= 1099511628211ull;
                }
            }
            stats.meanY = sum / static_cast<double>(ySize);
            stats.minY = minY;
            stats.maxY = maxY;
            stats.hash = hash;
            stats.valid = true;
        }
        buffer->Unlock();
    }
    buffer->Release();
    return stats;
}

int Fail(const wchar_t* what, HRESULT hr) {
    Print(L"%s failed: 0x%08X", what, static_cast<unsigned>(hr));
    return 1;
}

}  // namespace

int wmain(int argc, wchar_t** argv) {
    SetConsoleOutputCP(CP_UTF8);
    std::wstring nameNeedle = L"phone-as-webcam";
    int seconds = 4;
    int minFrames = 1;
    bool allowBlack = false;
    for (int i = 1; i < argc; ++i) {
        const std::wstring arg = argv[i];
        if (arg == L"--name" && i + 1 < argc) {
            nameNeedle = argv[++i];
        } else if (arg == L"--seconds" && i + 1 < argc) {
            seconds = _wtoi(argv[++i]);
        } else if (arg == L"--min-frames" && i + 1 < argc) {
            minFrames = _wtoi(argv[++i]);
        } else if (arg == L"--allow-black") {
            allowBlack = true;
        } else {
            Print(L"Usage: mf-vcam-reader [--name substr] [--seconds N] [--min-frames N] [--allow-black]");
            return 2;
        }
    }
    if (seconds <= 0) {
        seconds = 4;
    }
    if (minFrames <= 0) {
        minFrames = 1;
    }

    const HRESULT co = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    (void)co;
    HRESULT hr = MFStartup(MF_VERSION);
    if (FAILED(hr)) {
        return Fail(L"MFStartup", hr);
    }

    IMFAttributes* attrs = nullptr;
    hr = MFCreateAttributes(&attrs, 1);
    if (SUCCEEDED(hr)) {
        hr = attrs->SetGUID(MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID);
    }
    IMFActivate** devices = nullptr;
    UINT32 count = 0;
    if (SUCCEEDED(hr)) {
        hr = MFEnumDeviceSources(attrs, &devices, &count);
    }
    if (attrs != nullptr) {
        attrs->Release();
    }
    if (FAILED(hr)) {
        MFShutdown();
        CoUninitialize();
        return Fail(L"MFEnumDeviceSources", hr);
    }
    IMFActivate* chosen = nullptr;
    std::wstring chosenName;
    for (UINT32 i = 0; i < count; ++i) {
        WCHAR* name = nullptr;
        UINT32 nameLength = 0;
        if (SUCCEEDED(devices[i]->GetAllocatedString(MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, &name, &nameLength))) {
            const std::wstring friendly = name != nullptr ? name : L"";
            CoTaskMemFree(name);
            if (chosen == nullptr && friendly.find(nameNeedle) != std::wstring::npos) {
                chosen = devices[i];
                chosenName = friendly;
            }
        }
    }
    if (chosen == nullptr) {
        Print(L"no Media Foundation device matched \"%s\" (found %u devices)", nameNeedle.c_str(), count);
        for (UINT32 i = 0; i < count; ++i) {
            devices[i]->Release();
        }
        CoTaskMemFree(devices);
        MFShutdown();
        CoUninitialize();
        return 1;
    }
    chosen->AddRef();
    for (UINT32 i = 0; i < count; ++i) {
        devices[i]->Release();
    }
    CoTaskMemFree(devices);
    Print(L"Opening MF device: %s", chosenName.c_str());

    IMFMediaSource* source = nullptr;
    hr = chosen->ActivateObject(IID_PPV_ARGS(&source));
    if (FAILED(hr)) {
        chosen->Release();
        MFShutdown();
        CoUninitialize();
        return Fail(L"IMFActivate::ActivateObject", hr);
    }
    IMFSourceReader* reader = nullptr;
    hr = MFCreateSourceReaderFromMediaSource(source, nullptr, &reader);
    if (FAILED(hr)) {
        source->Release();
        chosen->Release();
        MFShutdown();
        CoUninitialize();
        return Fail(L"MFCreateSourceReaderFromMediaSource", hr);
    }

    IMFMediaType* currentType = nullptr;
    hr = reader->GetCurrentMediaType(static_cast<DWORD>(MF_SOURCE_READER_FIRST_VIDEO_STREAM), &currentType);
    uint32_t width = 0;
    uint32_t height = 0;
    if (SUCCEEDED(hr)) {
        (void)MFGetAttributeSize(currentType, MF_MT_FRAME_SIZE, &width, &height);
        GUID subtype = GUID_NULL;
        (void)currentType->GetGUID(MF_MT_SUBTYPE, &subtype);
        Print(L"Current media type: %ux%u subtype=%08X-%04X-%04X", width, height,
              static_cast<unsigned>(subtype.Data1), subtype.Data2, subtype.Data3);
        currentType->Release();
    } else {
        Print(L"GetCurrentMediaType failed: 0x%08X", static_cast<unsigned>(hr));
    }

    const auto start = std::chrono::steady_clock::now();
    const auto deadline = start + std::chrono::seconds(seconds);
    int frames = 0;
    int liveFrames = 0;
    int lastWidth = 0;
    int lastHeight = 0;
    std::vector<uint64_t> hashes;
    double lastMean = 0.0;
    while (std::chrono::steady_clock::now() < deadline) {
        DWORD streamIndex = 0;
        DWORD flags = 0;
        LONGLONG timestamp = 0;
        IMFSample* sample = nullptr;
        hr = reader->ReadSample(static_cast<DWORD>(MF_SOURCE_READER_FIRST_VIDEO_STREAM), 0, &streamIndex, &flags,
                                &timestamp, &sample);
        if (FAILED(hr)) {
            Print(L"ReadSample failed: 0x%08X", static_cast<unsigned>(hr));
            break;
        }
        if ((flags & MF_SOURCE_READERF_ENDOFSTREAM) != 0) {
            Print(L"End of stream");
            if (sample != nullptr) {
                sample->Release();
            }
            break;
        }
        if (sample == nullptr) {
            Sleep(10);
            continue;
        }
        IMFMediaType* sampleType = nullptr;
        uint32_t w = width;
        uint32_t h = height;
        if (SUCCEEDED(reader->GetCurrentMediaType(static_cast<DWORD>(MF_SOURCE_READER_FIRST_VIDEO_STREAM), &sampleType)) &&
            sampleType != nullptr) {
            (void)MFGetAttributeSize(sampleType, MF_MT_FRAME_SIZE, &w, &h);
            sampleType->Release();
        }
        const FrameStats stats = ComputeStatsFromContiguous(sample, w, h);
        ++frames;
        lastWidth = static_cast<int>(w);
        lastHeight = static_cast<int>(h);
        lastMean = stats.meanY;
        const bool isLive = stats.valid && !(stats.minY == 16 && stats.maxY == 16);
        if (isLive) {
            ++liveFrames;
        }
        if (stats.valid) {
            hashes.push_back(stats.hash);
            if (frames <= 3 || frames % 15 == 0) {
                Print(L"frame %d: %ux%u meanY=%.2f minY=%u maxY=%u hash=%016llX %s", frames, w, h, stats.meanY,
                      stats.minY, stats.maxY, static_cast<unsigned long long>(stats.hash),
                      isLive ? L"live" : L"black");
            }
        }
        sample->Release();
    }
    std::sort(hashes.begin(), hashes.end());
    const size_t distinct = static_cast<size_t>(std::unique(hashes.begin(), hashes.end()) - hashes.begin());
    Print(L"summary: frames=%d live_frames=%d distinct_luma=%zu size=%dx%d last_meanY=%.2f", frames, liveFrames,
          distinct, lastWidth, lastHeight, lastMean);

    const bool enoughFrames = frames >= minFrames;
    const bool ok = enoughFrames && (allowBlack || liveFrames > 0);
    reader->Release();
    source->Release();
    chosen->Release();
    MFShutdown();
    CoUninitialize();
    return ok ? 0 : 1;
}
