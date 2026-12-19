#include "vcam_filter.h"

#include <algorithm>
#include <cstring>
#include <cwchar>
#include <limits>
#include <new>
#include <vector>

#include "vcam_enum.h"

namespace vcam {

namespace {

constexpr DWORD kShmRetryIntervalMs = 250;
constexpr DWORD kBackingCheckIntervalMs = 500;
constexpr uint32_t kDefaultSourceWidth = 1280;
constexpr uint32_t kDefaultSourceHeight = 720;
constexpr DWORD kPropertySupportGet = 1;  // KSPROPERTY_SUPPORT_GET

#ifndef E_PROP_SET_UNSUPPORTED
#define E_PROP_SET_UNSUPPORTED HRESULT_FROM_WIN32(ERROR_SET_NOT_FOUND)
#endif
#ifndef E_PROP_ID_UNSUPPORTED
#define E_PROP_ID_UNSUPPORTED HRESULT_FROM_WIN32(ERROR_NOT_FOUND)
#endif

}  // namespace

VcamPin::VcamPin(VcamFilter* owner) : owner_(owner), shmName_(ShmNameFromEnvironment()) {}

VcamPin::~VcamPin() {
    Shutdown();
}

HRESULT STDMETHODCALLTYPE VcamPin::QueryInterface(REFIID riid, void** ppvObject) {
    if (ppvObject == nullptr) {
        return E_POINTER;
    }
    if (riid == __uuidof(IUnknown) || riid == __uuidof(IPin)) {
        *ppvObject = static_cast<IPin*>(this);
    } else if (riid == __uuidof(IAMStreamConfig)) {
        *ppvObject = static_cast<IAMStreamConfig*>(this);
    } else if (riid == __uuidof(IKsPropertySet)) {
        *ppvObject = static_cast<IKsPropertySet*>(this);
    } else {
        *ppvObject = nullptr;
        return E_NOINTERFACE;
    }
    AddRef();
    return S_OK;
}

ULONG STDMETHODCALLTYPE VcamPin::AddRef() {
    return owner_ != nullptr ? owner_->AddRef() : 0;
}

ULONG STDMETHODCALLTYPE VcamPin::Release() {
    return owner_ != nullptr ? owner_->Release() : 0;
}

// ---------------------------------------------------------------------------
// Media type helpers
// ---------------------------------------------------------------------------

VcamPin::ValidateResult VcamPin::ValidateMediaType(const AM_MEDIA_TYPE* pmt, VideoProfile* out) const {
    if (pmt == nullptr || out == nullptr) {
        return ValidateResult::NotAccepted;
    }
    if (pmt->majortype != MEDIATYPE_Video || pmt->formattype != FORMAT_VideoInfo) {
        return ValidateResult::NotAccepted;
    }
    if (pmt->pbFormat == nullptr || pmt->cbFormat < sizeof(VIDEOINFOHEADER)) {
        return ValidateResult::NotAccepted;
    }
    PixelFormat pixelFormat;
    if (!FormatFromSubtype(pmt->subtype, &pixelFormat)) {
        return ValidateResult::NotAccepted;
    }
    const auto* vih = reinterpret_cast<const VIDEOINFOHEADER*>(pmt->pbFormat);
    const BITMAPINFOHEADER& bmi = vih->bmiHeader;
    if (bmi.biSize != 0 && bmi.biSize < sizeof(BITMAPINFOHEADER)) {
        return ValidateResult::NotAccepted;
    }
    // Only positive biHeight is accepted: YUV caps are top-down, RGB caps are
    // bottom-up DIBs, and BuildMediaType() always advertises positive height.
    // Rejecting top-down RGB avoids silently flipping the image.
    if (bmi.biWidth <= 0 || bmi.biHeight <= 0) {
        return ValidateResult::NotAccepted;
    }
    if (bmi.biPlanes != 0 && bmi.biPlanes != 1) {
        return ValidateResult::NotAccepted;
    }
    const WORD expectedBits = static_cast<WORD>(BitsPerPixel(pixelFormat));
    if (bmi.biBitCount != 0 && bmi.biBitCount != expectedBits) {
        return ValidateResult::NotAccepted;
    }
    DWORD expectedCompression = BI_RGB;
    switch (pixelFormat) {
        case PixelFormat::Nv12:
            expectedCompression = MEDIASUBTYPE_NV12.Data1;
            break;
        case PixelFormat::Yuy2:
            expectedCompression = MEDIASUBTYPE_YUY2.Data1;
            break;
        case PixelFormat::Rgb32:
        case PixelFormat::Rgb24:
            expectedCompression = BI_RGB;
            break;
    }
    if (bmi.biCompression != expectedCompression) {
        return ValidateResult::NotAccepted;
    }
    const uint32_t width = static_cast<uint32_t>(bmi.biWidth);
    const uint32_t height = static_cast<uint32_t>(bmi.biHeight);
    const REFERENCE_TIME avg = vih->AvgTimePerFrame;
    if (avg < 0) {
        return ValidateResult::NotAccepted;
    }
    if (avg != 0) {
        const REFERENCE_TIME diff = avg > kFrameInterval100ns ? avg - kFrameInterval100ns : kFrameInterval100ns - avg;
        if (diff > 2000) {
            return ValidateResult::NotAccepted;
        }
    }
    for (const VideoProfile& profile : kVideoProfiles) {
        if (profile.format.format == pixelFormat && profile.format.width == width &&
            profile.format.height == height) {
            *out = profile;
            return ValidateResult::Ok;
        }
    }
    return ValidateResult::NotAccepted;
}

// ---------------------------------------------------------------------------
// IPin
// ---------------------------------------------------------------------------

HRESULT STDMETHODCALLTYPE VcamPin::Connect(IPin* pReceivePin, const AM_MEDIA_TYPE* pmt) {
    if (pReceivePin == nullptr) {
        return E_POINTER;
    }
    std::lock_guard<std::mutex> api(apiMutex_);

    FrameFormat preferred;
    {
        std::lock_guard<std::mutex> conn(connectionMutex_);
        if (connectedPin_ != nullptr) {
            return VFW_E_ALREADY_CONNECTED;
        }
        preferred = preferredFormat_;
    }

    // A concrete media type pins the negotiation to exactly one profile. A
    // null/wildcard type tries the preferred format first, then every other
    // supported profile in enumeration order.
    std::vector<VideoProfile> candidates;
    if (pmt != nullptr && pmt->formattype != GUID_NULL) {
        VideoProfile profile;
        if (ValidateMediaType(pmt, &profile) != ValidateResult::Ok) {
            return VFW_E_TYPE_NOT_ACCEPTED;
        }
        candidates.push_back(profile);
    } else {
        // Null media type, or a partially specified wildcard (formattype is
        // GUID_NULL). Honour any major type / subtype constraints the caller
        // supplied instead of blindly offering every video profile.
        bool filterBySubtype = false;
        PixelFormat wantedFormat = PixelFormat::Nv12;
        if (pmt != nullptr) {
            if (pmt->majortype != GUID_NULL && pmt->majortype != MEDIATYPE_Video) {
                return VFW_E_TYPE_NOT_ACCEPTED;
            }
            if (pmt->subtype != GUID_NULL) {
                if (!FormatFromSubtype(pmt->subtype, &wantedFormat)) {
                    return VFW_E_TYPE_NOT_ACCEPTED;
                }
                filterBySubtype = true;
            }
        }
        auto allowed = [filterBySubtype, wantedFormat](const FrameFormat& format) {
            return !filterBySubtype || format.format == wantedFormat;
        };
        if (allowed(preferred)) {
            candidates.push_back(VideoProfile{preferred});
        }
        for (const VideoProfile& profile : kVideoProfiles) {
            if (!(profile.format == preferred) && allowed(profile.format)) {
                candidates.push_back(profile);
            }
        }
        if (candidates.empty()) {
            return VFW_E_TYPE_NOT_ACCEPTED;
        }
    }

    HRESULT lastError = VFW_E_TYPE_NOT_ACCEPTED;
    for (const VideoProfile& profile : candidates) {
        AM_MEDIA_TYPE mt = {};
        if (!BuildMediaType(profile, &mt)) {
            return E_OUTOFMEMORY;
        }
        HRESULT hr = pReceivePin->ReceiveConnection(this, &mt);
        if (FAILED(hr)) {
            FreeMediaTypeFields(&mt);
            lastError = hr;
            continue;
        }

        // The downstream pin accepted our canonical media type. Negotiate the
        // allocator (use the downstream allocator when offered).
        IMemInputPin* input = nullptr;
        hr = pReceivePin->QueryInterface(__uuidof(IMemInputPin), reinterpret_cast<void**>(&input));
        if (FAILED(hr) || input == nullptr) {
            pReceivePin->Disconnect();
            FreeMediaTypeFields(&mt);
            return FAILED(hr) ? hr : E_FAIL;
        }
        IMemAllocator* alloc = nullptr;
        hr = input->GetAllocator(&alloc);
        if (FAILED(hr) || alloc == nullptr) {
            hr = CoCreateInstance(CLSID_MemoryAllocator, nullptr, CLSCTX_INPROC_SERVER, __uuidof(IMemAllocator),
                                  reinterpret_cast<void**>(&alloc));
        }
        if (FAILED(hr) || alloc == nullptr) {
            input->Release();
            pReceivePin->Disconnect();
            FreeMediaTypeFields(&mt);
            return FAILED(hr) ? hr : E_FAIL;
        }

        const size_t needed = profile.format.FrameSize();
        ALLOCATOR_PROPERTIES existing = {};
        alloc->GetProperties(&existing);
        ALLOCATOR_PROPERTIES request = {};
        request.cBuffers = existing.cBuffers > 2 ? existing.cBuffers : 2;
        request.cbBuffer =
            existing.cbBuffer > static_cast<long>(needed) ? existing.cbBuffer : static_cast<long>(needed);
        request.cbAlign = existing.cbAlign > 1 ? existing.cbAlign : 1;
        request.cbPrefix = existing.cbPrefix > 0 ? existing.cbPrefix : 0;
        ALLOCATOR_PROPERTIES actual = {};
        hr = alloc->SetProperties(&request, &actual);
        if (FAILED(hr) || actual.cbBuffer < static_cast<long>(needed)) {
            alloc->Release();
            input->Release();
            pReceivePin->Disconnect();
            FreeMediaTypeFields(&mt);
            return FAILED(hr) ? hr : E_FAIL;
        }
        // NotifyAllocator is advisory for some downstream pins; a rejection is
        // not fatal as long as Commit and GetBuffer work.
        (void)input->NotifyAllocator(alloc, FALSE);
        hr = alloc->Commit();
        if (FAILED(hr)) {
            alloc->Release();
            input->Release();
            pReceivePin->Disconnect();
            FreeMediaTypeFields(&mt);
            return hr;
        }

        {
            std::lock_guard<std::mutex> conn(connectionMutex_);
            connectedPin_ = pReceivePin;
            connectedPin_->AddRef();
            inputPin_ = input;      // reference from QueryInterface
            allocator_ = alloc;     // reference from GetAllocator/CoCreateInstance
            activeFormat_ = profile.format;
            activeType_ = mt;       // ownership of pbFormat moves into activeType_
            hasActiveType_ = true;
        }
        return S_OK;
    }
    return lastError;
}

HRESULT STDMETHODCALLTYPE VcamPin::ReceiveConnection(IPin* pConnector, const AM_MEDIA_TYPE* pmt) {
    (void)pConnector;
    (void)pmt;
    return E_UNEXPECTED;  // this is an output pin
}

HRESULT VcamPin::DisconnectLocked() {
    {
        std::lock_guard<std::mutex> conn(connectionMutex_);
        if (connectedPin_ == nullptr) {
            return S_FALSE;
        }
    }
    // Stop the streaming thread and decommit the allocator while the
    // connection fields are still intact. The Filter Graph Manager is
    // responsible for disconnecting the peer pin; calling pin->Disconnect()
    // here would violate the IPin::Disconnect contract and could re-enter
    // this pin while apiMutex_ is held.
    StopStreamingLocked();

    IPin* pin = nullptr;
    IMemInputPin* input = nullptr;
    IMemAllocator* alloc = nullptr;
    {
        std::lock_guard<std::mutex> conn(connectionMutex_);
        pin = connectedPin_;
        connectedPin_ = nullptr;
        input = inputPin_;
        inputPin_ = nullptr;
        alloc = allocator_;
        allocator_ = nullptr;
        ClearActiveTypeLocked();
    }
    if (alloc != nullptr) {
        alloc->Decommit();  // idempotent: StopStreamingLocked already did this
        alloc->Release();
    }
    if (input != nullptr) {
        input->Release();
    }
    if (pin != nullptr) {
        pin->Release();
    }
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamPin::Disconnect() {
    std::lock_guard<std::mutex> api(apiMutex_);
    return DisconnectLocked();
}

HRESULT STDMETHODCALLTYPE VcamPin::ConnectedTo(IPin** pPin) {
    if (pPin == nullptr) {
        return E_POINTER;
    }
    std::lock_guard<std::mutex> conn(connectionMutex_);
    if (connectedPin_ == nullptr) {
        *pPin = nullptr;
        return VFW_E_NOT_CONNECTED;
    }
    *pPin = connectedPin_;
    connectedPin_->AddRef();
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamPin::ConnectionMediaType(AM_MEDIA_TYPE* pmt) {
    if (pmt == nullptr) {
        return E_POINTER;
    }
    std::lock_guard<std::mutex> conn(connectionMutex_);
    if (!hasActiveType_) {
        return VFW_E_NOT_CONNECTED;
    }
    AM_MEDIA_TYPE copy = {};
    if (!CopyMediaType(activeType_, &copy)) {
        return E_OUTOFMEMORY;
    }
    *pmt = copy;
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamPin::QueryPinInfo(PIN_INFO* pInfo) {
    if (pInfo == nullptr) {
        return E_POINTER;
    }
    std::memset(pInfo, 0, sizeof(*pInfo));
    pInfo->pFilter = owner_ != nullptr ? static_cast<IBaseFilter*>(owner_) : nullptr;
    if (pInfo->pFilter != nullptr) {
        pInfo->pFilter->AddRef();
    }
    pInfo->dir = PINDIR_OUTPUT;
    wcsncpy_s(pInfo->achName, kPinId, _TRUNCATE);
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamPin::QueryDirection(PIN_DIRECTION* pPinDir) {
    if (pPinDir == nullptr) {
        return E_POINTER;
    }
    *pPinDir = PINDIR_OUTPUT;
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamPin::QueryId(LPWSTR* Id) {
    if (Id == nullptr) {
        return E_POINTER;
    }
    const size_t chars = std::wcslen(kPinId) + 1;
    auto* copy = static_cast<LPWSTR>(CoTaskMemAlloc(chars * sizeof(wchar_t)));
    if (copy == nullptr) {
        return E_OUTOFMEMORY;
    }
    std::memcpy(copy, kPinId, chars * sizeof(wchar_t));
    *Id = copy;
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamPin::QueryAccept(const AM_MEDIA_TYPE* pmt) {
    if (pmt == nullptr) {
        return E_POINTER;
    }
    VideoProfile profile;
    return ValidateMediaType(pmt, &profile) == ValidateResult::Ok ? S_OK : S_FALSE;
}

HRESULT STDMETHODCALLTYPE VcamPin::EnumMediaTypes(IEnumMediaTypes** ppEnum) {
    if (ppEnum == nullptr) {
        return E_POINTER;
    }
    auto* enumerator = new (std::nothrow) VcamEnumMediaTypes();
    if (enumerator == nullptr) {
        *ppEnum = nullptr;
        return E_OUTOFMEMORY;
    }
    *ppEnum = static_cast<IEnumMediaTypes*>(enumerator);
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamPin::QueryInternalConnections(IPin** apPin, ULONG* nPin) {
    (void)apPin;
    if (nPin != nullptr) {
        *nPin = 0;
    }
    return E_NOTIMPL;
}

HRESULT STDMETHODCALLTYPE VcamPin::EndOfStream() {
    return E_NOTIMPL;
}

HRESULT STDMETHODCALLTYPE VcamPin::BeginFlush() {
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamPin::EndFlush() {
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamPin::NewSegment(REFERENCE_TIME tStart, REFERENCE_TIME tStop, double dRate) {
    (void)tStart;
    (void)tStop;
    (void)dRate;
    return S_OK;
}

// ---------------------------------------------------------------------------
// IAMStreamConfig
// ---------------------------------------------------------------------------

HRESULT STDMETHODCALLTYPE VcamPin::SetFormat(AM_MEDIA_TYPE* pmt) {
    if (pmt == nullptr) {
        return E_POINTER;
    }
    std::lock_guard<std::mutex> api(apiMutex_);
    VideoProfile profile;
    if (ValidateMediaType(pmt, &profile) != ValidateResult::Ok) {
        return VFW_E_TYPE_NOT_ACCEPTED;
    }
    std::lock_guard<std::mutex> conn(connectionMutex_);
    if (connectedPin_ != nullptr) {
        return (activeFormat_ == profile.format) ? S_OK : VFW_E_ALREADY_CONNECTED;
    }
    preferredFormat_ = profile.format;
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamPin::GetFormat(AM_MEDIA_TYPE** ppmt) {
    if (ppmt == nullptr) {
        return E_POINTER;
    }
    *ppmt = nullptr;
    AM_MEDIA_TYPE* out = static_cast<AM_MEDIA_TYPE*>(CoTaskMemAlloc(sizeof(AM_MEDIA_TYPE)));
    if (out == nullptr) {
        return E_OUTOFMEMORY;
    }
    {
        std::lock_guard<std::mutex> conn(connectionMutex_);
        if (connectedPin_ != nullptr && hasActiveType_) {
            if (!CopyMediaType(activeType_, out)) {
                CoTaskMemFree(out);
                return E_OUTOFMEMORY;
            }
            *ppmt = out;
            return S_OK;
        }
        if (!BuildMediaType(VideoProfile{preferredFormat_}, out)) {
            CoTaskMemFree(out);
            return E_OUTOFMEMORY;
        }
    }
    *ppmt = out;
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamPin::GetNumberOfCapabilities(int* piCount, int* piSize) {
    if (piCount == nullptr || piSize == nullptr) {
        return E_POINTER;
    }
    *piCount = static_cast<int>(kVideoProfileCount);
    *piSize = static_cast<int>(sizeof(VIDEO_STREAM_CONFIG_CAPS));
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamPin::GetStreamCaps(int iIndex, AM_MEDIA_TYPE** ppmt, BYTE* pSCC) {
    if (ppmt == nullptr || pSCC == nullptr) {
        return E_POINTER;
    }
    *ppmt = nullptr;
    if (iIndex < 0) {
        return E_INVALIDARG;
    }
    if (static_cast<size_t>(iIndex) >= kVideoProfileCount) {
        return S_FALSE;
    }
    const VideoProfile& profile = kVideoProfiles[iIndex];
    auto* mt = static_cast<AM_MEDIA_TYPE*>(CoTaskMemAlloc(sizeof(AM_MEDIA_TYPE)));
    if (mt == nullptr) {
        return E_OUTOFMEMORY;
    }
    if (!BuildMediaType(profile, mt)) {
        CoTaskMemFree(mt);
        return E_OUTOFMEMORY;
    }

    auto* scc = reinterpret_cast<VIDEO_STREAM_CONFIG_CAPS*>(pSCC);
    std::memset(scc, 0, sizeof(*scc));
    const FrameFormat& fmt = profile.format;
    const LONG w = static_cast<LONG>(fmt.width);
    const LONG h = static_cast<LONG>(fmt.height);
    scc->guid = FORMAT_VideoInfo;
    scc->VideoStandard = 0;
    scc->InputSize = {w, h};
    scc->MinCroppingSize = {w, h};
    scc->MaxCroppingSize = {w, h};
    scc->CropGranularityX = 1;
    scc->CropGranularityY = 1;
    scc->CropAlignX = 0;
    scc->CropAlignY = 0;
    scc->MinOutputSize = {w, h};
    scc->MaxOutputSize = {w, h};
    scc->OutputGranularityX = 0;
    scc->OutputGranularityY = 0;
    scc->StretchTapsX = 0;
    scc->StretchTapsY = 0;
    scc->ShrinkTapsX = 0;
    scc->ShrinkTapsY = 0;
    scc->MinFrameInterval = kFrameInterval100ns;
    scc->MaxFrameInterval = kFrameInterval100ns;
    const LONG bitsPerSecond = static_cast<LONG>(fmt.FrameSize() * 8u * kFrameRate);
    scc->MinBitsPerSecond = bitsPerSecond;
    scc->MaxBitsPerSecond = bitsPerSecond;
    *ppmt = mt;
    return S_OK;
}

// ---------------------------------------------------------------------------
// IKsPropertySet: pin category
// ---------------------------------------------------------------------------

HRESULT STDMETHODCALLTYPE VcamPin::Set(REFGUID guidPropSet, DWORD dwID, void* pInstanceData, DWORD cbInstanceData,
                                       void* pPropData, DWORD cbPropData) {
    (void)dwID;
    (void)pInstanceData;
    (void)cbInstanceData;
    (void)pPropData;
    (void)cbPropData;
    if (guidPropSet != AMPROPSETID_Pin) {
        return E_PROP_SET_UNSUPPORTED;
    }
    return E_PROP_ID_UNSUPPORTED;
}

HRESULT STDMETHODCALLTYPE VcamPin::Get(REFGUID guidPropSet, DWORD dwPropID, void* pInstanceData, DWORD cbInstanceData,
                                       void* pPropData, DWORD cbPropData, DWORD* pcbReturned) {
    (void)pInstanceData;
    (void)cbInstanceData;
    if (pcbReturned != nullptr) {
        *pcbReturned = 0;
    }
    if (guidPropSet != AMPROPSETID_Pin) {
        return E_PROP_SET_UNSUPPORTED;
    }
    if (dwPropID != AMPROPERTY_PIN_CATEGORY) {
        return E_PROP_ID_UNSUPPORTED;
    }
    if (pcbReturned != nullptr) {
        *pcbReturned = sizeof(GUID);
    }
    if (pPropData == nullptr) {
        return S_OK;
    }
    if (cbPropData < sizeof(GUID)) {
        return E_INVALIDARG;
    }
    const GUID category = PIN_CATEGORY_CAPTURE;
    std::memcpy(pPropData, &category, sizeof(GUID));
    return S_OK;
}

HRESULT STDMETHODCALLTYPE VcamPin::QuerySupported(REFGUID guidPropSet, DWORD dwPropID, DWORD* pSupport) {
    if (guidPropSet != AMPROPSETID_Pin) {
        return E_PROP_SET_UNSUPPORTED;
    }
    if (dwPropID != AMPROPERTY_PIN_CATEGORY) {
        return E_PROP_ID_UNSUPPORTED;
    }
    if (pSupport != nullptr) {
        *pSupport = kPropertySupportGet;
    }
    return S_OK;
}

// ---------------------------------------------------------------------------
// Streaming state machine
// ---------------------------------------------------------------------------

void VcamPin::ClearActiveTypeLocked() {
    if (hasActiveType_) {
        FreeMediaTypeFields(&activeType_);
        hasActiveType_ = false;
    }
    std::memset(&activeType_, 0, sizeof(activeType_));
}

void VcamPin::ResetCaptureEngineLocked() {
    shm_.Close();
    sourceWidth_ = kDefaultSourceWidth;
    sourceHeight_ = kDefaultSourceHeight;
    const size_t blackSize = static_cast<size_t>(sourceWidth_) * sourceHeight_ * 3 / 2;
    nv12_.assign(blackSize, 0);
    FillBlackNv12(sourceWidth_, sourceHeight_, nv12_.data());
    nextShmOpenAttempt_ = std::chrono::steady_clock::time_point{};
    nextBackingCheck_ = std::chrono::steady_clock::time_point{};
}

void VcamPin::StopStreamingLocked() {
    {
        std::lock_guard<std::mutex> lock(stateMutex_);
        stopRequested_ = true;
        state_ = State_Stopped;
    }
    stateCv_.notify_all();

    // If the streaming thread is blocked (or about to block) inside
    // IMemAllocator::GetBuffer(), decommit the allocator to unblock it before
    // joining. bufferMutex_ ensures that a thread which raced past GetBuffer
    // cannot touch the sample memory once Decommit has run.
    IMemAllocator* allocToRelease = nullptr;
    {
        std::lock_guard<std::mutex> bufLock(bufferMutex_);
        stopForBuffer_ = true;
        if (inGetBuffer_) {
            std::lock_guard<std::mutex> connLock(connectionMutex_);
            if (allocator_ != nullptr) {
                allocator_->AddRef();
                allocToRelease = allocator_;
            }
        }
    }
    // Decommit outside the locks: stopForBuffer_ stays set until after the
    // join, so a streaming thread racing out of GetBuffer() still observes
    // abortSample == true and releases its sample without touching the data.
    if (allocToRelease != nullptr) {
        allocToRelease->Decommit();
        allocToRelease->Release();
    }

    if (thread_.joinable()) {
        thread_.join();
    }
    {
        std::lock_guard<std::mutex> bufLock(bufferMutex_);
        inGetBuffer_ = false;
        stopForBuffer_ = false;
    }
    {
        std::lock_guard<std::mutex> lock(stateMutex_);
        stopRequested_ = false;
        prerollDelivered_ = false;
    }

    // With no streaming thread running, decommit the allocator so its buffers
    // are released while stopped. The next Run()/Pause() commits it again.
    IMemAllocator* alloc = nullptr;
    {
        std::lock_guard<std::mutex> connLock(connectionMutex_);
        alloc = allocator_;
        if (alloc != nullptr) {
            alloc->AddRef();
        }
    }
    if (alloc != nullptr) {
        alloc->Decommit();
        alloc->Release();
    }

    // Release the single-reader lock between streaming sessions so other
    // readers can attach while the camera is stopped.
    shm_.Close();
    nextShmOpenAttempt_ = std::chrono::steady_clock::time_point{};
    nextBackingCheck_ = std::chrono::steady_clock::time_point{};
}

HRESULT VcamPin::BeginFromStoppedLocked(FILTER_STATE target) {
    // Reap a thread that ended on its own after a downstream error.
    if (thread_.joinable()) {
        thread_.join();
    }
    IMemAllocator* alloc = nullptr;
    {
        std::lock_guard<std::mutex> conn(connectionMutex_);
        alloc = allocator_;
        if (alloc != nullptr) {
            alloc->AddRef();
        }
    }
    if (alloc == nullptr) {
        return VFW_E_NOT_CONNECTED;
    }
    // Downstream pins (or our own Stop()) may have decommitted the allocator
    // while stopped; commit it again before restarting on the same graph.
    const HRESULT commitHr = alloc->Commit();
    alloc->Release();
    if (FAILED(commitHr)) {
        return commitHr;
    }
    {
        std::lock_guard<std::mutex> bufLock(bufferMutex_);
        inGetBuffer_ = false;
        stopForBuffer_ = false;
    }
    try {
        ResetCaptureEngineLocked();
    } catch (...) {
        return E_OUTOFMEMORY;
    }
    {
        std::lock_guard<std::mutex> lock(stateMutex_);
        stopRequested_ = false;
        prerollDelivered_ = false;
        state_ = target;
        try {
            thread_ = std::thread(&VcamPin::StreamingThread, this);
        } catch (...) {
            state_ = State_Stopped;
            stateCv_.notify_all();
            return E_FAIL;
        }
    }
    stateCv_.notify_all();
    return S_OK;
}

HRESULT VcamPin::Run() {
    std::lock_guard<std::mutex> api(apiMutex_);
    {
        std::lock_guard<std::mutex> conn(connectionMutex_);
        if (connectedPin_ == nullptr) {
            return VFW_E_NOT_CONNECTED;
        }
    }
    bool restart = false;
    {
        std::lock_guard<std::mutex> lock(stateMutex_);
        if (state_ == State_Stopped) {
            restart = true;
        } else if (state_ == State_Paused) {
            state_ = State_Running;
            prerollDelivered_ = true;
        }
    }
    if (restart) {
        return BeginFromStoppedLocked(State_Running);
    }
    stateCv_.notify_all();
    return S_OK;
}

HRESULT VcamPin::Pause() {
    std::lock_guard<std::mutex> api(apiMutex_);
    {
        std::lock_guard<std::mutex> conn(connectionMutex_);
        if (connectedPin_ == nullptr) {
            return VFW_E_NOT_CONNECTED;
        }
    }
    bool restart = false;
    {
        std::lock_guard<std::mutex> lock(stateMutex_);
        if (state_ == State_Stopped) {
            restart = true;
        } else if (state_ == State_Running) {
            state_ = State_Paused;
            // Already streaming: no new preroll frame is required, simply hold
            // further deliveries until Run().
            prerollDelivered_ = true;
        }
    }
    if (restart) {
        return BeginFromStoppedLocked(State_Paused);
    }
    stateCv_.notify_all();
    return S_OK;
}

HRESULT VcamPin::Stop() {
    std::lock_guard<std::mutex> api(apiMutex_);
    StopStreamingLocked();
    stateCv_.notify_all();
    return S_OK;
}

HRESULT VcamPin::GetState(DWORD milliseconds, FILTER_STATE* state) {
    if (state == nullptr) {
        return E_POINTER;
    }
    std::unique_lock<std::mutex> lock(stateMutex_);
    *state = state_;
    if (state_ == State_Stopped || state_ == State_Running) {
        return S_OK;
    }
    // Paused: complete once the preroll frame has been delivered.
    if (prerollDelivered_) {
        return S_OK;
    }
    if (milliseconds == 0) {
        return VFW_S_STATE_INTERMEDIATE;
    }
    auto ready = [this] { return stopRequested_ || state_ != State_Paused || prerollDelivered_; };
    if (milliseconds == INFINITE) {
        stateCv_.wait(lock, ready);
    } else {
        stateCv_.wait_for(lock, std::chrono::milliseconds(milliseconds), ready);
    }
    *state = state_;
    if (state_ == State_Stopped || state_ == State_Running) {
        return S_OK;
    }
    return prerollDelivered_ ? S_OK : VFW_S_STATE_INTERMEDIATE;
}

void VcamPin::Shutdown() {
    std::lock_guard<std::mutex> api(apiMutex_);
    (void)DisconnectLocked();
}

// ---------------------------------------------------------------------------
// Streaming thread and capture engine
// ---------------------------------------------------------------------------

void VcamPin::RefreshShmFrame() {
    using clock = std::chrono::steady_clock;
    const auto now = clock::now();

    if (!shm_.IsOpen()) {
        if (now < nextShmOpenAttempt_) {
            return;
        }
        if (!shm_.Open(shmName_)) {
            nextShmOpenAttempt_ = now + std::chrono::milliseconds(kShmRetryIntervalMs);
            return;
        }
        nextBackingCheck_ = now + std::chrono::milliseconds(kBackingCheckIntervalMs);
    } else if (now >= nextBackingCheck_) {
        nextBackingCheck_ = now + std::chrono::milliseconds(kBackingCheckIntervalMs);
        if (!shm_.IsBackingCurrent()) {
            // The host dropped (or replaced) its backing file. Close our view
            // to release the lock/handles and try to attach to a restarted
            // host right away.
            shm_.Close();
            if (!shm_.Open(shmName_)) {
                nextShmOpenAttempt_ = now + std::chrono::milliseconds(kShmRetryIntervalMs);
                return;
            }
        }
    }

    ShmFrameInfo info;
    const ShmReadResult result = shm_.ReadLatest(&nv12_, &info);
    if (result == ShmReadResult::NewFrame) {
        sourceWidth_ = info.width;
        sourceHeight_ = info.height;
    } else if (result == ShmReadResult::Error) {
        // Corrupt header/state: drop this reader and revalidate on a later
        // retry. The last valid frame (or black) keeps flowing meanwhile.
        shm_.Close();
        nextShmOpenAttempt_ = now + std::chrono::milliseconds(kShmRetryIntervalMs);
    }
}

HRESULT VcamPin::DeliverOneSample(IMemInputPin* input, IMemAllocator* allocator, const FrameFormat& format,
                                  uint64_t frameIndex, bool preroll) {
    IMediaSample* sample = nullptr;

    // Mark that we are about to block in GetBuffer. StopStreamingLocked()
    // checks this flag under bufferMutex_ before deciding to Decommit.
    {
        std::lock_guard<std::mutex> lock(bufferMutex_);
        if (stopForBuffer_) {
            return E_ABORT;
        }
        inGetBuffer_ = true;
    }
    HRESULT hr = allocator->GetBuffer(&sample, nullptr, nullptr, 0);
    bool abortSample = false;
    {
        std::lock_guard<std::mutex> lock(bufferMutex_);
        inGetBuffer_ = false;
        abortSample = stopForBuffer_;
    }
    if (FAILED(hr)) {
        if (sample != nullptr) {
            sample->Release();
        }
        return hr;
    }
    if (sample == nullptr) {
        return E_FAIL;
    }
    if (abortSample) {
        // Stop() raced with GetBuffer() and may have decommitted the allocator
        // to wake us. Do not touch the sample memory; just release the sample.
        sample->Release();
        return E_ABORT;
    }

    BYTE* buffer = nullptr;
    hr = sample->GetPointer(&buffer);
    const size_t needed = format.FrameSize();
    const long sampleSize = sample->GetSize();
    if (SUCCEEDED(hr) &&
        (buffer == nullptr || sampleSize <= 0 || static_cast<size_t>(sampleSize) < needed)) {
        hr = E_FAIL;
    }
    if (SUCCEEDED(hr) && (nv12_.empty() || sourceWidth_ == 0 || sourceHeight_ == 0)) {
        hr = E_FAIL;
    }
    if (SUCCEEDED(hr)) {
        RefreshShmFrame();
        ConvertNv12(nv12_.data(), sourceWidth_, sourceHeight_, buffer, format);
        sample->SetActualDataLength(static_cast<long>(needed));
        REFERENCE_TIME rtStart = static_cast<REFERENCE_TIME>((frameIndex * 10000000ull) / kFrameRate);
        REFERENCE_TIME rtEnd = static_cast<REFERENCE_TIME>(((frameIndex + 1) * 10000000ull) / kFrameRate);
        sample->SetTime(&rtStart, &rtEnd);
        sample->SetSyncPoint(TRUE);
        sample->SetDiscontinuity(FALSE);
        sample->SetPreroll(preroll ? TRUE : FALSE);
        hr = input->Receive(sample);
    }
    sample->Release();
    return hr;
}

void VcamPin::StreamingThread() {
    // Backstop so no C++ exception (e.g. std::bad_alloc while allocating
    // conversion scratch buffers) can escape the std::thread entry point.
    try {
        StreamingThreadMain();
    } catch (...) {
        {
            std::lock_guard<std::mutex> lock(stateMutex_);
            if (!stopRequested_) {
                prerollDelivered_ = true;
                state_ = State_Stopped;
            }
        }
        stateCv_.notify_all();
    }
}

void VcamPin::StreamingThreadMain() {
    using clock = std::chrono::steady_clock;
    const HRESULT comHr = CoInitializeEx(nullptr, COINIT_MULTITHREADED);

    // The connection is immutable while the thread is alive.
    IMemInputPin* input = nullptr;
    IMemAllocator* allocator = nullptr;
    FrameFormat format;
    {
        std::lock_guard<std::mutex> conn(connectionMutex_);
        input = inputPin_;
        allocator = allocator_;
        format = activeFormat_;
        if (input != nullptr) {
            input->AddRef();
        }
        if (allocator != nullptr) {
            allocator->AddRef();
        }
    }

    // Single exit path: on an unexpected exit (downstream error or missing
    // connection) mark the filter Stopped and wake GetState() waiters so a
    // later Run()/Pause() can restart cleanly.
    auto finish = [&](bool failed) {
        {
            std::lock_guard<std::mutex> lock(stateMutex_);
            if (!stopRequested_ && (failed || input == nullptr || allocator == nullptr)) {
                // Thread ended on its own: report Stopped so GetState wakes
                // and a later Run/Pause can restart from Stopped.
                prerollDelivered_ = true;
                state_ = State_Stopped;
            }
        }
        stateCv_.notify_all();
        if (input != nullptr) {
            input->Release();
        }
        if (allocator != nullptr) {
            allocator->Release();
        }
        if (SUCCEEDED(comHr)) {
            CoUninitialize();
        }
    };

    if (input == nullptr || allocator == nullptr) {
        finish(true);
        return;
    }

    const auto interval = std::chrono::nanoseconds(kFrameIntervalNs);
    auto nextDeadline = clock::now();
    bool haveDeadline = false;
    uint64_t frameIndex = 0;

    for (;;) {
        bool deliverPreroll = false;
        {
            std::unique_lock<std::mutex> lock(stateMutex_);
            for (;;) {
                if (stopRequested_) {
                    lock.unlock();
                    finish(false);
                    return;
                }
                if (state_ == State_Running) {
                    if (haveDeadline) {
                        const auto now = clock::now();
                        if (now < nextDeadline) {
                            stateCv_.wait_until(lock, nextDeadline, [this] {
                                return stopRequested_ || state_ != State_Running;
                            });
                            continue;
                        }
                    }
                    break;
                }
                if (state_ == State_Paused) {
                    if (!prerollDelivered_) {
                        deliverPreroll = true;
                        break;
                    }
                    stateCv_.wait(lock, [this] { return stopRequested_ || state_ != State_Paused; });
                    continue;
                }
                stateCv_.wait(lock, [this] { return stopRequested_ || state_ != State_Stopped; });
            }
        }

        const HRESULT hr = DeliverOneSample(input, allocator, format, frameIndex, deliverPreroll);
        if (hr == S_FALSE) {
            // Downstream was busy: back off briefly and retry without consuming
            // a frame index.
            std::unique_lock<std::mutex> lock(stateMutex_);
            stateCv_.wait_for(lock, std::chrono::milliseconds(10), [this] { return stopRequested_; });
            continue;
        }
        if (FAILED(hr)) {
            finish(true);
            return;
        }
        ++frameIndex;

        const auto now = clock::now();
        if (deliverPreroll) {
            {
                std::lock_guard<std::mutex> lock(stateMutex_);
                prerollDelivered_ = true;
            }
            stateCv_.notify_all();
            haveDeadline = false;
        } else if (!haveDeadline) {
            nextDeadline = now + interval;
            haveDeadline = true;
        } else {
            nextDeadline += interval;
            if (nextDeadline + interval < now) {
                // Resynchronize after a long downstream stall instead of
                // bursting frames back to back.
                nextDeadline = now + interval;
            }
        }
    }
}

}  // namespace vcam
