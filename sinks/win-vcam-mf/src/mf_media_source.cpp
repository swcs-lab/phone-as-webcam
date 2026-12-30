#include <windows.h>
#include <initguid.h>

#include "mf_media_source.h"

#include <propvarutil.h>

#include <new>

#include "mf_module.h"

namespace vcam_mf {

namespace {

// IKsControl IID from ks.h (declared via DEFINE_GUID, which is not instantiated
// in every translation unit).
constexpr GUID kIidIKsControl = {0x28f54685,
                                 0x06fd,
                                 0x11d2,
                                 {0xb2, 0x7a, 0x00, 0xa0, 0xc9, 0x22, 0x31, 0x96}};

HRESULT CreateLegacySensorProfileCollection(IUnknown** outCollection) {
    if (outCollection == nullptr) {
        return E_POINTER;
    }
    *outCollection = nullptr;
    IMFSensorProfileCollection* collection = nullptr;
    HRESULT hr = MFCreateSensorProfileCollection(&collection);
    if (FAILED(hr)) {
        return hr;
    }
    IMFSensorProfile* profile = nullptr;
    hr = MFCreateSensorProfile(KSCAMERAPROFILE_Legacy, 0, nullptr, &profile);
    if (SUCCEEDED(hr)) {
        hr = profile->AddProfileFilter(0, L"((RES==;FRT<=30,1;SUT==))");
    }
    if (SUCCEEDED(hr)) {
        hr = collection->AddProfile(profile);
    }
    if (profile != nullptr) {
        profile->Release();
    }
    if (FAILED(hr)) {
        collection->Release();
        return hr;
    }
    *outCollection = collection;
    return S_OK;
}

}  // namespace

MfVcamMediaSource::MfVcamMediaSource() {
    ModuleObjectCreated();
}

MfVcamMediaSource::~MfVcamMediaSource() {
    // Shutdown() should already have released everything; release defensively.
    if (stream_ != nullptr) {
        stream_->Shutdown();
        stream_->Release();
    }
    if (eventQueue_ != nullptr) {
        eventQueue_->Shutdown();
        eventQueue_->Release();
    }
    if (presentationDescriptor_ != nullptr) {
        presentationDescriptor_->Release();
    }
    if (sourceAttributes_ != nullptr) {
        sourceAttributes_->Release();
    }
    ModuleObjectDestroyed();
}

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::QueryInterface(REFIID riid, void** ppv) {
    if (ppv == nullptr) {
        return E_POINTER;
    }
    *ppv = nullptr;
    if (riid == IID_IUnknown || riid == IID_IMFMediaEventGenerator || riid == IID_IMFMediaSource ||
        riid == IID_IMFMediaSourceEx) {
        *ppv = static_cast<IMFMediaSourceEx*>(this);
    } else if (riid == IID_IMFGetService) {
        *ppv = static_cast<IMFGetService*>(this);
    } else if (riid == kIidIKsControl) {
        *ppv = static_cast<IKsControl*>(this);
    } else if (riid == IID_IMFSampleAllocatorControl) {
        *ppv = static_cast<IMFSampleAllocatorControl*>(this);
    } else {
        return E_NOINTERFACE;
    }
    AddRef();
    return S_OK;
}

ULONG STDMETHODCALLTYPE MfVcamMediaSource::AddRef() {
    return refCount_.fetch_add(1, std::memory_order_relaxed) + 1;
}

ULONG STDMETHODCALLTYPE MfVcamMediaSource::Release() {
    const ULONG count = refCount_.fetch_sub(1, std::memory_order_acq_rel) - 1;
    if (count == 0) {
        delete this;
    }
    return count;
}

HRESULT MfVcamMediaSource::CheckShutdownLocked() const {
    if (shutdown_ || state_ == SourceState::Shutdown) {
        return MF_E_SHUTDOWN;
    }
    return S_OK;
}

HRESULT MfVcamMediaSource::Initialize(IMFAttributes* activateAttributes) {
    std::lock_guard<std::mutex> lock(mutex_);
    if (initialized_) {
        return MF_E_ALREADY_INITIALIZED;
    }
    HRESULT hr = MFCreateEventQueue(&eventQueue_);
    if (FAILED(hr)) {
        return hr;
    }
    hr = MFCreateAttributes(&sourceAttributes_, 8);
    if (SUCCEEDED(hr) && activateAttributes != nullptr) {
        hr = activateAttributes->CopyAllItems(sourceAttributes_);
    }
    if (SUCCEEDED(hr)) {
        IUnknown* profileCollection = nullptr;
        hr = CreateLegacySensorProfileCollection(&profileCollection);
        if (SUCCEEDED(hr)) {
            hr = sourceAttributes_->SetUnknown(MF_DEVICEMFT_SENSORPROFILE_COLLECTION, profileCollection);
            profileCollection->Release();
        }
    }
    if (FAILED(hr)) {
        return hr;
    }

    auto* stream = new (std::nothrow) MfVcamMediaStream();
    if (stream == nullptr) {
        return E_OUTOFMEMORY;
    }
    hr = stream->Initialize(this, 0);
    if (FAILED(hr)) {
        stream->Release();
        return hr;
    }

    IMFStreamDescriptor* streamDescriptor = nullptr;
    hr = stream->GetStreamDescriptor(&streamDescriptor);
    if (SUCCEEDED(hr)) {
        hr = MFCreatePresentationDescriptor(1, &streamDescriptor, &presentationDescriptor_);
        streamDescriptor->Release();
    }
    if (FAILED(hr)) {
        // The stream holds a parent reference until Shutdown(); release both
        // sides on failure so no source/stream cycle leaks.
        stream->Shutdown();
        stream->Release();
        return hr;
    }
    stream_ = stream;
    state_ = SourceState::Stopped;
    initialized_ = true;
    return S_OK;
}

// ---------------------------------------------------------------------------
// IMFMediaEventGenerator
// ---------------------------------------------------------------------------

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::BeginGetEvent(IMFAsyncCallback* pCallback, IUnknown* punkState) {
    IMFMediaEventQueue* queue = nullptr;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        const HRESULT hr = CheckShutdownLocked();
        if (FAILED(hr)) {
            return hr;
        }
        queue = eventQueue_;
        if (queue == nullptr) {
            return MF_E_SHUTDOWN;
        }
        queue->AddRef();
    }
    const HRESULT hr = queue->BeginGetEvent(pCallback, punkState);
    queue->Release();
    return hr;
}

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::EndGetEvent(IMFAsyncResult* pResult, IMFMediaEvent** ppEvent) {
    IMFMediaEventQueue* queue = nullptr;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        const HRESULT hr = CheckShutdownLocked();
        if (FAILED(hr)) {
            return hr;
        }
        queue = eventQueue_;
        if (queue == nullptr) {
            return MF_E_SHUTDOWN;
        }
        queue->AddRef();
    }
    const HRESULT hr = queue->EndGetEvent(pResult, ppEvent);
    queue->Release();
    return hr;
}

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::GetEvent(DWORD dwFlags, IMFMediaEvent** ppEvent) {
    IMFMediaEventQueue* queue = nullptr;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        const HRESULT hr = CheckShutdownLocked();
        if (FAILED(hr)) {
            return hr;
        }
        queue = eventQueue_;
        if (queue == nullptr) {
            return MF_E_SHUTDOWN;
        }
        queue->AddRef();
    }
    // GetEvent can block indefinitely; it runs without holding the source mutex.
    const HRESULT hr = queue->GetEvent(dwFlags, ppEvent);
    queue->Release();
    return hr;
}

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::QueueEvent(MediaEventType met, REFGUID guidExtendedType,
                                                        HRESULT hrStatus, const PROPVARIANT* pvValue) {
    IMFMediaEventQueue* queue = nullptr;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        const HRESULT hr = CheckShutdownLocked();
        if (FAILED(hr)) {
            return hr;
        }
        queue = eventQueue_;
        if (queue == nullptr) {
            return MF_E_SHUTDOWN;
        }
        queue->AddRef();
    }
    const HRESULT hr = queue->QueueEventParamVar(met, guidExtendedType, hrStatus, pvValue);
    queue->Release();
    return hr;
}

// ---------------------------------------------------------------------------
// IMFMediaSource
// ---------------------------------------------------------------------------

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::GetCharacteristics(DWORD* pdwCharacteristics) {
    if (pdwCharacteristics == nullptr) {
        return E_POINTER;
    }
    *pdwCharacteristics = 0;
    std::lock_guard<std::mutex> lock(mutex_);
    const HRESULT hr = CheckShutdownLocked();
    if (FAILED(hr)) {
        return hr;
    }
    *pdwCharacteristics = MFMEDIASOURCE_IS_LIVE;
    return S_OK;
}

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::CreatePresentationDescriptor(
    IMFPresentationDescriptor** ppPresentationDescriptor) {
    if (ppPresentationDescriptor == nullptr) {
        return E_POINTER;
    }
    *ppPresentationDescriptor = nullptr;
    std::lock_guard<std::mutex> lock(mutex_);
    const HRESULT hr = CheckShutdownLocked();
    if (FAILED(hr)) {
        return hr;
    }
    if (!initialized_ || presentationDescriptor_ == nullptr) {
        return E_UNEXPECTED;
    }
    return presentationDescriptor_->Clone(ppPresentationDescriptor);
}

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::Start(IMFPresentationDescriptor* pPresentationDescriptor,
                                                   const GUID* pguidTimeFormat,
                                                   const PROPVARIANT* pvarStartPosition) {
    std::lock_guard<std::mutex> lock(mutex_);
    if (CheckShutdownLocked() != S_OK) {
        return MF_E_SHUTDOWN;
    }
    if (!initialized_) {
        return MF_E_NOT_INITIALIZED;
    }
    if (pPresentationDescriptor == nullptr || pvarStartPosition == nullptr) {
        return E_INVALIDARG;
    }
    if (pguidTimeFormat != nullptr && *pguidTimeFormat != GUID_NULL) {
        return MF_E_UNSUPPORTED_TIME_FORMAT;
    }
    if (pvarStartPosition->vt != VT_EMPTY && pvarStartPosition->vt != VT_I8) {
        return MF_E_UNSUPPORTED_TIME_FORMAT;
    }
    // FrameServer may reuse the same media source instance for a new client
    // without calling Stop() after the previous client disconnects. Treat a
    // new Start() while already started/paused as a fresh client session:
    // stop the existing stream silently and deselect it so the normal start
    // path below can select and start it again.
    if (state_ == SourceState::Started || state_ == SourceState::Paused) {
        const HRESULT stop_hr = stream_->Stop(false);
        if (FAILED(stop_hr)) {
            return stop_hr;
        }
        if (presentationDescriptor_ != nullptr) {
            (void)presentationDescriptor_->DeselectStream(0);
        }
        state_ = SourceState::Stopped;
    } else if (state_ != SourceState::Stopped) {
        return MF_E_INVALID_STATE_TRANSITION;
    }
    DWORD count = 0;
    HRESULT hr = pPresentationDescriptor->GetStreamDescriptorCount(&count);
    if (FAILED(hr)) {
        return hr;
    }
    if (count != 1) {
        return E_INVALIDARG;
    }
    BOOL selected = FALSE;
    IMFStreamDescriptor* streamDescriptor = nullptr;
    hr = pPresentationDescriptor->GetStreamDescriptorByIndex(0, &selected, &streamDescriptor);
    if (FAILED(hr)) {
        return hr;
    }
    DWORD streamId = 0;
    hr = streamDescriptor->GetStreamIdentifier(&streamId);
    if (FAILED(hr) || streamId != 0) {
        streamDescriptor->Release();
        return FAILED(hr) ? hr : MF_E_INVALIDSTREAMNUMBER;
    }
    if (selected != FALSE) {
        IMFMediaTypeHandler* handler = nullptr;
        IMFMediaType* mediaType = nullptr;
        hr = streamDescriptor->GetMediaTypeHandler(&handler);
        if (SUCCEEDED(hr)) {
            hr = handler->GetCurrentMediaType(&mediaType);
            handler->Release();
        }
        streamDescriptor->Release();
        streamDescriptor = nullptr;
        if (FAILED(hr)) {
            return hr;
        }
        if (!MfVcamMediaStream::IsSupportedMediaType(mediaType, nullptr, nullptr)) {
            mediaType->Release();
            return MF_E_INVALIDMEDIATYPE;
        }
        hr = presentationDescriptor_->SelectStream(0);
        if (FAILED(hr)) {
            mediaType->Release();
            return hr;
        }
        // Start the stream before advertising MENewStream so a start failure
        // does not emit a stream event that never became active.
        hr = stream_->Start(mediaType);
        mediaType->Release();
        if (SUCCEEDED(hr)) {
            IUnknown* streamUnknown = nullptr;
            hr = stream_->QueryInterface(IID_PPV_ARGS(&streamUnknown));
            if (SUCCEEDED(hr)) {
                hr = eventQueue_->QueueEventParamUnk(MENewStream, GUID_NULL, S_OK, streamUnknown);
                streamUnknown->Release();
            }
        }
        if (FAILED(hr)) {
            (void)stream_->Stop(false);
            (void)presentationDescriptor_->DeselectStream(0);
            return hr;
        }
    } else {
        streamDescriptor->Release();
    }

    PROPVARIANT startTime;
    PropVariantInit(&startTime);
    hr = InitPropVariantFromInt64(MFGetSystemTime(), &startTime);
    if (SUCCEEDED(hr)) {
        hr = eventQueue_->QueueEventParamVar(MESourceStarted, GUID_NULL, S_OK, &startTime);
        PropVariantClear(&startTime);
    }
    if (FAILED(hr)) {
        (void)stream_->Stop(false);
        if (presentationDescriptor_ != nullptr) {
            (void)presentationDescriptor_->DeselectStream(0);
        }
        return hr;
    }
    state_ = SourceState::Started;
    return S_OK;
}

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::Stop() {
    std::lock_guard<std::mutex> lock(mutex_);
    const HRESULT shutdown = CheckShutdownLocked();
    if (FAILED(shutdown)) {
        return shutdown;
    }
    if (state_ != SourceState::Started && state_ != SourceState::Paused) {
        return MF_E_INVALID_STATE_TRANSITION;
    }
    state_ = SourceState::Stopped;
    HRESULT hr = stream_->Stop(true);
    if (FAILED(hr)) {
        return hr;
    }
    if (presentationDescriptor_ != nullptr) {
        (void)presentationDescriptor_->DeselectStream(0);
    }
    PROPVARIANT stopTime;
    PropVariantInit(&stopTime);
    hr = InitPropVariantFromInt64(MFGetSystemTime(), &stopTime);
    if (SUCCEEDED(hr)) {
        hr = eventQueue_->QueueEventParamVar(MESourceStopped, GUID_NULL, S_OK, &stopTime);
        PropVariantClear(&stopTime);
    }
    return hr;
}

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::Pause() {
    std::lock_guard<std::mutex> lock(mutex_);
    const HRESULT shutdown = CheckShutdownLocked();
    if (FAILED(shutdown)) {
        return shutdown;
    }
    // Live camera source: pause is supported by pausing the stream. FrameServer
    // may pause a camera when a consumer temporarily stops reading.
    if (state_ == SourceState::Paused) {
        return S_OK;
    }
    if (state_ != SourceState::Started) {
        return MF_E_INVALID_STATE_TRANSITION;
    }
    HRESULT hr = stream_->SetStreamState(MF_STREAM_STATE_PAUSED);
    if (FAILED(hr)) {
        return hr;
    }
    state_ = SourceState::Paused;
    if (eventQueue_ != nullptr) {
        hr = eventQueue_->QueueEventParamVar(MESourcePaused, GUID_NULL, S_OK, nullptr);
    }
    return hr;
}

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::Shutdown() {
    IMFMediaEventQueue* queue = nullptr;
    IMFPresentationDescriptor* descriptor = nullptr;
    IMFAttributes* attributes = nullptr;
    MfVcamMediaStream* stream = nullptr;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        if (shutdown_) {
            return S_OK;
        }
        shutdown_ = true;
        state_ = SourceState::Shutdown;
        queue = eventQueue_;
        eventQueue_ = nullptr;
        descriptor = presentationDescriptor_;
        presentationDescriptor_ = nullptr;
        attributes = sourceAttributes_;
        sourceAttributes_ = nullptr;
        stream = stream_;
        stream_ = nullptr;
    }
    if (stream != nullptr) {
        stream->Shutdown();
        stream->Release();
    }
    if (queue != nullptr) {
        queue->Shutdown();
        queue->Release();
    }
    if (descriptor != nullptr) {
        descriptor->Release();
    }
    if (attributes != nullptr) {
        attributes->Release();
    }
    return S_OK;
}

// ---------------------------------------------------------------------------
// IMFMediaSourceEx
// ---------------------------------------------------------------------------

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::GetSourceAttributes(IMFAttributes** ppAttributes) {
    if (ppAttributes == nullptr) {
        return E_POINTER;
    }
    *ppAttributes = nullptr;
    std::lock_guard<std::mutex> lock(mutex_);
    const HRESULT hr = CheckShutdownLocked();
    if (FAILED(hr)) {
        return hr;
    }
    if (sourceAttributes_ == nullptr) {
        return MF_E_NOT_INITIALIZED;
    }
    // Video capture sources must return a reference to the live attribute store.
    sourceAttributes_->AddRef();
    *ppAttributes = sourceAttributes_;
    return S_OK;
}

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::GetStreamAttributes(DWORD dwStreamIdentifier,
                                                                 IMFAttributes** ppAttributes) {
    if (ppAttributes == nullptr) {
        return E_POINTER;
    }
    *ppAttributes = nullptr;
    std::lock_guard<std::mutex> lock(mutex_);
    const HRESULT hr = CheckShutdownLocked();
    if (FAILED(hr)) {
        return hr;
    }
    if (dwStreamIdentifier != 0) {
        return MF_E_INVALIDSTREAMNUMBER;
    }
    if (stream_ == nullptr) {
        return MF_E_NOT_INITIALIZED;
    }
    return stream_->GetAttributes(ppAttributes);
}

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::SetD3DManager(IUnknown* pManager) {
    // CPU system-memory source: report not implemented so callers do not hand
    // us a D3D-only allocator.
    (void)pManager;
    return E_NOTIMPL;
}

// ---------------------------------------------------------------------------
// IMFGetService
// ---------------------------------------------------------------------------

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::GetService(REFGUID guidService, REFIID riid, LPVOID* ppvObject) {
    (void)guidService;
    (void)riid;
    if (ppvObject == nullptr) {
        return E_POINTER;
    }
    *ppvObject = nullptr;
    std::lock_guard<std::mutex> lock(mutex_);
    const HRESULT hr = CheckShutdownLocked();
    if (FAILED(hr)) {
        return hr;
    }
    return MF_E_UNSUPPORTED_SERVICE;
}

// ---------------------------------------------------------------------------
// IKsControl (no camera controls implemented)
// ---------------------------------------------------------------------------

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::KsProperty(PKSPROPERTY pProperty, ULONG ulPropertyLength,
                                                        LPVOID pPropertyData, ULONG ulDataLength,
                                                        ULONG* pBytesReturned) {
    (void)pProperty;
    (void)ulPropertyLength;
    (void)pPropertyData;
    (void)ulDataLength;
    if (pBytesReturned != nullptr) {
        *pBytesReturned = 0;
    }
    return HRESULT_FROM_WIN32(ERROR_SET_NOT_FOUND);
}

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::KsMethod(PKSMETHOD pMethod, ULONG ulMethodLength, LPVOID pMethodData,
                                                      ULONG ulDataLength, ULONG* pBytesReturned) {
    (void)pMethod;
    (void)ulMethodLength;
    (void)pMethodData;
    (void)ulDataLength;
    if (pBytesReturned != nullptr) {
        *pBytesReturned = 0;
    }
    return HRESULT_FROM_WIN32(ERROR_SET_NOT_FOUND);
}

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::KsEvent(PKSEVENT pEvent, ULONG ulEventLength, LPVOID pEventData,
                                                     ULONG ulDataLength, ULONG* pBytesReturned) {
    (void)pEvent;
    (void)ulEventLength;
    (void)pEventData;
    (void)ulDataLength;
    if (pBytesReturned != nullptr) {
        *pBytesReturned = 0;
    }
    return HRESULT_FROM_WIN32(ERROR_SET_NOT_FOUND);
}

// ---------------------------------------------------------------------------
// IMFSampleAllocatorControl
// ---------------------------------------------------------------------------

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::SetDefaultAllocator(DWORD dwOutputStreamID, IUnknown* pAllocator) {
    if (dwOutputStreamID != 0) {
        return MF_E_INVALIDSTREAMNUMBER;
    }
    std::lock_guard<std::mutex> lock(mutex_);
    const HRESULT hr = CheckShutdownLocked();
    if (FAILED(hr)) {
        return hr;
    }
    if (stream_ == nullptr) {
        return MF_E_NOT_INITIALIZED;
    }
    if (pAllocator == nullptr) {
        return stream_->SetSampleAllocator(nullptr);
    }
    IMFVideoSampleAllocator* allocator = nullptr;
    const HRESULT qi = pAllocator->QueryInterface(IID_PPV_ARGS(&allocator));
    if (FAILED(qi)) {
        return qi;
    }
    const HRESULT result = stream_->SetSampleAllocator(allocator);
    allocator->Release();
    return result;
}

HRESULT STDMETHODCALLTYPE MfVcamMediaSource::GetAllocatorUsage(DWORD dwOutputStreamID, DWORD* pdwInputStreamID,
                                                               MFSampleAllocatorUsage* peUsage) {
    if (pdwInputStreamID == nullptr || peUsage == nullptr) {
        return E_POINTER;
    }
    *pdwInputStreamID = 0;
    *peUsage = MFSampleAllocatorUsage_UsesProvidedAllocator;
    if (dwOutputStreamID != 0) {
        return MF_E_INVALIDSTREAMNUMBER;
    }
    std::lock_guard<std::mutex> lock(mutex_);
    const HRESULT hr = CheckShutdownLocked();
    if (FAILED(hr)) {
        return hr;
    }
    *pdwInputStreamID = dwOutputStreamID;
    *peUsage = MFSampleAllocatorUsage_UsesProvidedAllocator;
    return S_OK;
}

}  // namespace vcam_mf
