#include <windows.h>
#include <initguid.h>

#include <ks.h>
#include <ksproxy.h>
#include <ksmedia.h>

#include "mf_media_stream.h"

#include <cstring>

#include "mf_ids.h"
#include "mf_media_source.h"
#include "mf_module.h"

namespace vcam_mf {

namespace {

constexpr uint32_t kFps = 30;
constexpr REFERENCE_TIME kFrameDuration100ns = 333333;  // 100 ns units (33.3333 ms)

struct SupportedSize {
    uint32_t width;
    uint32_t height;
};

constexpr SupportedSize kSupportedSizes[] = {
    {1280, 720}, {640, 480}, {1920, 1080}, {640, 360}, {320, 240},
};

bool IsSupportedSize(uint32_t width, uint32_t height) {
    for (const auto& size : kSupportedSizes) {
        if (size.width == width && size.height == height) {
            return true;
        }
    }
    return false;
}

HRESULT CreateNv12Type(uint32_t width, uint32_t height, IMFMediaType** out) {
    IMFMediaType* type = nullptr;
    HRESULT hr = MFCreateMediaType(&type);
    if (FAILED(hr)) {
        return hr;
    }
    const uint32_t frameSize = width * height * 3 / 2;
    hr = type->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video);
    if (SUCCEEDED(hr)) hr = type->SetGUID(MF_MT_SUBTYPE, MFVideoFormat_NV12);
    if (SUCCEEDED(hr)) hr = type->SetUINT32(MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive);
    if (SUCCEEDED(hr)) hr = type->SetUINT32(MF_MT_ALL_SAMPLES_INDEPENDENT, TRUE);
    if (SUCCEEDED(hr)) hr = MFSetAttributeSize(type, MF_MT_FRAME_SIZE, width, height);
    if (SUCCEEDED(hr)) hr = MFSetAttributeRatio(type, MF_MT_FRAME_RATE, kFps, 1);
    if (SUCCEEDED(hr)) hr = MFSetAttributeRatio(type, MF_MT_FRAME_RATE_RANGE_MIN, kFps, 1);
    if (SUCCEEDED(hr)) hr = MFSetAttributeRatio(type, MF_MT_FRAME_RATE_RANGE_MAX, kFps, 1);
    if (SUCCEEDED(hr)) hr = MFSetAttributeRatio(type, MF_MT_PIXEL_ASPECT_RATIO, 1, 1);
    if (SUCCEEDED(hr)) hr = type->SetUINT32(MF_MT_DEFAULT_STRIDE, width);
    if (SUCCEEDED(hr)) hr = type->SetUINT32(MF_MT_FIXED_SIZE_SAMPLES, TRUE);
    if (SUCCEEDED(hr)) hr = type->SetUINT32(MF_MT_SAMPLE_SIZE, frameSize);
    if (SUCCEEDED(hr)) hr = type->SetUINT32(MF_MT_AVG_BITRATE, frameSize * 8u * kFps);
    if (FAILED(hr)) {
        type->Release();
        return hr;
    }
    *out = type;
    return S_OK;
}

HRESULT SetStreamAttributes(IMFAttributes* attrs) {
    if (attrs == nullptr) {
        return E_POINTER;
    }
    HRESULT hr = attrs->SetGUID(MF_DEVICESTREAM_STREAM_CATEGORY, PINNAME_VIDEO_CAPTURE);
    if (SUCCEEDED(hr)) hr = attrs->SetUINT32(MF_DEVICESTREAM_STREAM_ID, 0);
    if (SUCCEEDED(hr)) hr = attrs->SetUINT32(MF_DEVICESTREAM_FRAMESERVER_SHARED, 1);
    if (SUCCEEDED(hr)) {
        hr = attrs->SetUINT32(MF_DEVICESTREAM_ATTRIBUTE_FRAMESOURCE_TYPES, MFFrameSourceTypes_Color);
    }
    return hr;
}

}  // namespace

MfVcamMediaStream::MfVcamMediaStream() {
    ModuleObjectCreated();
}

MfVcamMediaStream::~MfVcamMediaStream() {
    // Defensive cleanup; Shutdown() is expected to have released resources.
    if (eventQueue_ != nullptr) {
        eventQueue_->Shutdown();
        eventQueue_->Release();
    }
    if (attributes_ != nullptr) {
        attributes_->Release();
    }
    if (streamDescriptor_ != nullptr) {
        streamDescriptor_->Release();
    }
    if (currentMediaType_ != nullptr) {
        currentMediaType_->Release();
    }
    if (providedAllocator_ != nullptr) {
        providedAllocator_->Release();
    }
    if (ownAllocator_ != nullptr) {
        ownAllocator_->Release();
    }
    if (parent_ != nullptr) {
        parent_->Release();
    }
    ModuleObjectDestroyed();
}

HRESULT STDMETHODCALLTYPE MfVcamMediaStream::QueryInterface(REFIID riid, void** ppv) {
    if (ppv == nullptr) {
        return E_POINTER;
    }
    *ppv = nullptr;
    if (riid == IID_IUnknown || riid == IID_IMFMediaEventGenerator || riid == IID_IMFMediaStream ||
        riid == IID_IMFMediaStream2) {
        *ppv = static_cast<IMFMediaStream2*>(this);
        AddRef();
        return S_OK;
    }
    return E_NOINTERFACE;
}

ULONG STDMETHODCALLTYPE MfVcamMediaStream::AddRef() {
    return refCount_.fetch_add(1, std::memory_order_relaxed) + 1;
}

ULONG STDMETHODCALLTYPE MfVcamMediaStream::Release() {
    const ULONG count = refCount_.fetch_sub(1, std::memory_order_acq_rel) - 1;
    if (count == 0) {
        delete this;
    }
    return count;
}

HRESULT MfVcamMediaStream::CheckShutdownLocked() const {
    return shutdown_ ? MF_E_SHUTDOWN : S_OK;
}

HRESULT MfVcamMediaStream::Initialize(MfVcamMediaSource* parent, DWORD streamId) {
    if (parent == nullptr) {
        return E_INVALIDARG;
    }
    std::lock_guard<std::mutex> lock(mutex_);
    if (parent_ != nullptr || eventQueue_ != nullptr) {
        return MF_E_ALREADY_INITIALIZED;
    }
    streamId_ = streamId;
    HRESULT hr = parent->QueryInterface(IID_PPV_ARGS(&parent_));
    if (FAILED(hr)) {
        return hr;
    }
    hr = MFCreateEventQueue(&eventQueue_);
    if (FAILED(hr)) {
        parent_->Release();
        parent_ = nullptr;
        return hr;
    }
    hr = MFCreateAttributes(&attributes_, 4);
    if (SUCCEEDED(hr)) {
        hr = SetStreamAttributes(attributes_);
    }
    if (FAILED(hr)) {
        return hr;
    }

    IMFMediaType* types[ARRAYSIZE(kSupportedSizes)] = {};
    constexpr size_t count = ARRAYSIZE(kSupportedSizes);
    for (size_t i = 0; i < count && SUCCEEDED(hr); ++i) {
        hr = CreateNv12Type(kSupportedSizes[i].width, kSupportedSizes[i].height, &types[i]);
    }
    if (SUCCEEDED(hr)) {
        hr = MFCreateStreamDescriptor(streamId_, static_cast<DWORD>(count), types, &streamDescriptor_);
    }
    for (auto*& type : types) {
        if (type != nullptr) {
            type->Release();
            type = nullptr;
        }
    }
    if (FAILED(hr)) {
        return hr;
    }
    hr = SetStreamAttributes(streamDescriptor_);
    if (FAILED(hr)) {
        return hr;
    }
    IMFMediaTypeHandler* handler = nullptr;
    hr = streamDescriptor_->GetMediaTypeHandler(&handler);
    if (SUCCEEDED(hr)) {
        IMFMediaType* defaultType = nullptr;
        hr = CreateNv12Type(kSupportedSizes[0].width, kSupportedSizes[0].height, &defaultType);
        if (SUCCEEDED(hr)) {
            hr = handler->SetCurrentMediaType(defaultType);
        }
        if (SUCCEEDED(hr)) {
            hr = handler->GetCurrentMediaType(&currentMediaType_);
        }
        if (defaultType != nullptr) {
            defaultType->Release();
        }
        handler->Release();
    }
    if (FAILED(hr)) {
        return hr;
    }
    state_ = MF_STREAM_STATE_STOPPED;
    return S_OK;
}

HRESULT MfVcamMediaStream::GetAttributes(IMFAttributes** ppAttributes) {
    if (ppAttributes == nullptr) {
        return E_POINTER;
    }
    *ppAttributes = nullptr;
    std::lock_guard<std::mutex> lock(mutex_);
    HRESULT hr = CheckShutdownLocked();
    if (FAILED(hr)) {
        return hr;
    }
    if (attributes_ == nullptr) {
        return MF_E_NOT_INITIALIZED;
    }
    attributes_->AddRef();
    *ppAttributes = attributes_;
    return S_OK;
}

HRESULT STDMETHODCALLTYPE MfVcamMediaStream::BeginGetEvent(IMFAsyncCallback* pCallback, IUnknown* punkState) {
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

HRESULT STDMETHODCALLTYPE MfVcamMediaStream::EndGetEvent(IMFAsyncResult* pResult, IMFMediaEvent** ppEvent) {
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

HRESULT STDMETHODCALLTYPE MfVcamMediaStream::GetEvent(DWORD dwFlags, IMFMediaEvent** ppEvent) {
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
    // GetEvent may block; it is called without holding the stream mutex.
    const HRESULT hr = queue->GetEvent(dwFlags, ppEvent);
    queue->Release();
    return hr;
}

HRESULT STDMETHODCALLTYPE MfVcamMediaStream::QueueEvent(MediaEventType met, REFGUID guidExtendedType,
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

HRESULT STDMETHODCALLTYPE MfVcamMediaStream::GetMediaSource(IMFMediaSource** ppMediaSource) {
    if (ppMediaSource == nullptr) {
        return E_POINTER;
    }
    *ppMediaSource = nullptr;
    std::lock_guard<std::mutex> lock(mutex_);
    const HRESULT hr = CheckShutdownLocked();
    if (FAILED(hr)) {
        return hr;
    }
    if (parent_ == nullptr) {
        return E_UNEXPECTED;
    }
    return parent_->QueryInterface(IID_PPV_ARGS(ppMediaSource));
}

HRESULT STDMETHODCALLTYPE MfVcamMediaStream::GetStreamDescriptor(IMFStreamDescriptor** ppStreamDescriptor) {
    if (ppStreamDescriptor == nullptr) {
        return E_POINTER;
    }
    *ppStreamDescriptor = nullptr;
    std::lock_guard<std::mutex> lock(mutex_);
    const HRESULT hr = CheckShutdownLocked();
    if (FAILED(hr)) {
        return hr;
    }
    if (streamDescriptor_ == nullptr) {
        return E_UNEXPECTED;
    }
    streamDescriptor_->AddRef();
    *ppStreamDescriptor = streamDescriptor_;
    return S_OK;
}

bool MfVcamMediaStream::IsSupportedMediaType(IMFMediaType* mediaType, uint32_t* width, uint32_t* height) {
    if (mediaType == nullptr) {
        return false;
    }
    GUID major = GUID_NULL;
    GUID subtype = GUID_NULL;
    if (FAILED(mediaType->GetGUID(MF_MT_MAJOR_TYPE, &major)) || major != MFMediaType_Video) {
        return false;
    }
    if (FAILED(mediaType->GetGUID(MF_MT_SUBTYPE, &subtype)) || subtype != MFVideoFormat_NV12) {
        return false;
    }
    UINT32 interlace = 0;
    if (SUCCEEDED(mediaType->GetUINT32(MF_MT_INTERLACE_MODE, &interlace)) &&
        interlace != MFVideoInterlace_Progressive) {
        return false;
    }
    UINT32 rateNumerator = 0;
    UINT32 rateDenominator = 0;
    if (SUCCEEDED(MFGetAttributeRatio(mediaType, MF_MT_FRAME_RATE, &rateNumerator, &rateDenominator))) {
        if (rateDenominator == 0 ||
            static_cast<uint64_t>(rateNumerator) != static_cast<uint64_t>(kFps) * rateDenominator) {
            return false;
        }
    }
    UINT32 w = 0;
    UINT32 h = 0;
    if (FAILED(MFGetAttributeSize(mediaType, MF_MT_FRAME_SIZE, &w, &h))) {
        return false;
    }
    if (!IsSupportedSize(w, h)) {
        return false;
    }
    if (width != nullptr) {
        *width = w;
    }
    if (height != nullptr) {
        *height = h;
    }
    return true;
}

HRESULT MfVcamMediaStream::EnsureAllocatorLocked(IMFVideoSampleAllocator** outAllocator) {
    if (outAllocator == nullptr) {
        return E_POINTER;
    }
    *outAllocator = nullptr;
    if (currentMediaType_ == nullptr) {
        return MF_E_INVALIDMEDIATYPE;
    }
    if (ownAllocator_ == nullptr) {
        IMFVideoSampleAllocatorEx* ex = nullptr;
        HRESULT hr = MFCreateVideoSampleAllocatorEx(IID_PPV_ARGS(&ex));
        if (FAILED(hr)) {
            return hr;
        }
        hr = ex->QueryInterface(IID_PPV_ARGS(&ownAllocator_));
        ex->Release();
        if (FAILED(hr)) {
            return hr;
        }
    }
    IMFVideoSampleAllocator* chosen = providedAllocator_ != nullptr ? providedAllocator_ : ownAllocator_;
    if (allocatorInitialized_ && activeAllocator_ == chosen) {
        *outAllocator = chosen;
        return S_OK;
    }
    if (activeAllocator_ != nullptr) {
        (void)activeAllocator_->UninitializeSampleAllocator();
    }
    allocatorInitialized_ = false;
    activeAllocator_ = nullptr;
    HRESULT hr = chosen->InitializeSampleAllocator(10, currentMediaType_);
    if (FAILED(hr) && chosen != ownAllocator_) {
        // A provided allocator that refuses our media type: fall back to our
        // own allocator instead of failing the stream.
        (void)chosen->UninitializeSampleAllocator();
        chosen = ownAllocator_;
        hr = chosen->InitializeSampleAllocator(10, currentMediaType_);
    }
    if (FAILED(hr)) {
        return hr;
    }
    activeAllocator_ = chosen;
    allocatorInitialized_ = true;
    *outAllocator = chosen;
    return S_OK;
}

HRESULT MfVcamMediaStream::StartInternalLocked(bool sendEvent, IMFMediaType* newMediaType) {
    bool mediaTypeChanged = false;
    if (newMediaType != nullptr) {
        uint32_t width = 0;
        uint32_t height = 0;
        if (!IsSupportedMediaType(newMediaType, &width, &height)) {
            return MF_E_INVALIDMEDIATYPE;
        }
        BOOL match = FALSE;
        if (currentMediaType_ != nullptr) {
            (void)currentMediaType_->Compare(newMediaType, MF_ATTRIBUTES_MATCH_ALL_ITEMS, &match);
        }
        if (currentMediaType_ == nullptr || match == FALSE) {
            newMediaType->AddRef();
            if (currentMediaType_ != nullptr) {
                currentMediaType_->Release();
            }
            currentMediaType_ = newMediaType;
            mediaTypeChanged = true;
        }
    }
    if (currentMediaType_ == nullptr) {
        return MF_E_INVALIDMEDIATYPE;
    }
    bool startedFrameSource = false;
    if (state_ != MF_STREAM_STATE_RUNNING || mediaTypeChanged) {
        IMFVideoSampleAllocator* allocator = nullptr;
        HRESULT hr = EnsureAllocatorLocked(&allocator);
        if (FAILED(hr)) {
            return hr;
        }
        uint32_t width = 0;
        uint32_t height = 0;
        (void)MFGetAttributeSize(currentMediaType_, MF_MT_FRAME_SIZE, &width, &height);
        hr = frameSource_.Start(CrossShmDir(), ShmName(), width, height);
        if (FAILED(hr)) {
            if (activeAllocator_ != nullptr) {
                (void)activeAllocator_->UninitializeSampleAllocator();
            }
            activeAllocator_ = nullptr;
            allocatorInitialized_ = false;
            return hr;
        }
        startedFrameSource = true;
    }
    if (sendEvent && eventQueue_ != nullptr) {
        const HRESULT hr = eventQueue_->QueueEventParamVar(MEStreamStarted, GUID_NULL, S_OK, nullptr);
        if (FAILED(hr)) {
            if (state_ != MF_STREAM_STATE_RUNNING) {
                if (startedFrameSource) {
                    frameSource_.Stop();
                }
                if (activeAllocator_ != nullptr) {
                    (void)activeAllocator_->UninitializeSampleAllocator();
                }
                activeAllocator_ = nullptr;
                allocatorInitialized_ = false;
            }
            return hr;
        }
    }
    state_ = MF_STREAM_STATE_RUNNING;
    return S_OK;
}

HRESULT MfVcamMediaStream::StopInternalLocked(bool sendEvent) {
    state_ = MF_STREAM_STATE_STOPPED;
    frameSource_.Stop();
    if (activeAllocator_ != nullptr) {
        (void)activeAllocator_->UninitializeSampleAllocator();
    }
    allocatorInitialized_ = false;
    activeAllocator_ = nullptr;
    if (sendEvent && eventQueue_ != nullptr) {
        return eventQueue_->QueueEventParamVar(MEStreamStopped, GUID_NULL, S_OK, nullptr);
    }
    return S_OK;
}

HRESULT MfVcamMediaStream::Start(IMFMediaType* mediaType) {
    std::lock_guard<std::mutex> lock(mutex_);
    const HRESULT hr = CheckShutdownLocked();
    if (FAILED(hr)) {
        return hr;
    }
    return StartInternalLocked(true, mediaType);
}

HRESULT MfVcamMediaStream::Stop(bool sendEvent) {
    std::lock_guard<std::mutex> lock(mutex_);
    const HRESULT hr = CheckShutdownLocked();
    if (FAILED(hr)) {
        return hr;
    }
    return StopInternalLocked(sendEvent);
}

void MfVcamMediaStream::Shutdown() {
    IMFMediaEventQueue* queue = nullptr;
    IMFAttributes* attributes = nullptr;
    IMFStreamDescriptor* descriptor = nullptr;
    IMFMediaType* mediaType = nullptr;
    IMFVideoSampleAllocator* provided = nullptr;
    IMFVideoSampleAllocator* own = nullptr;
    IMFVideoSampleAllocator* active = nullptr;
    IMFMediaSourceEx* parent = nullptr;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        if (shutdown_) {
            return;
        }
        shutdown_ = true;
        state_ = MF_STREAM_STATE_STOPPED;
        frameSource_.Stop();
        queue = eventQueue_;
        eventQueue_ = nullptr;
        attributes = attributes_;
        attributes_ = nullptr;
        descriptor = streamDescriptor_;
        streamDescriptor_ = nullptr;
        mediaType = currentMediaType_;
        currentMediaType_ = nullptr;
        provided = providedAllocator_;
        providedAllocator_ = nullptr;
        own = ownAllocator_;
        ownAllocator_ = nullptr;
        active = activeAllocator_;
        activeAllocator_ = nullptr;
        parent = parent_;
        parent_ = nullptr;
    }
    if (active != nullptr) {
        (void)active->UninitializeSampleAllocator();
    }
    if (queue != nullptr) {
        queue->Shutdown();
        queue->Release();
    }
    if (provided != nullptr) {
        provided->Release();
    }
    if (own != nullptr) {
        own->Release();
    }
    if (attributes != nullptr) {
        attributes->Release();
    }
    if (descriptor != nullptr) {
        descriptor->Release();
    }
    if (mediaType != nullptr) {
        mediaType->Release();
    }
    if (parent != nullptr) {
        parent->Release();
    }
}

HRESULT MfVcamMediaStream::SetSampleAllocator(IMFVideoSampleAllocator* allocator) {
    std::lock_guard<std::mutex> lock(mutex_);
    const HRESULT hr = CheckShutdownLocked();
    if (FAILED(hr)) {
        return hr;
    }
    // Only a stopped stream may exchange its allocator (paused streams may
    // still reference the previous active allocator).
    if (state_ != MF_STREAM_STATE_STOPPED) {
        return MF_E_INVALIDREQUEST;
    }
    if (providedAllocator_ != nullptr && activeAllocator_ == providedAllocator_) {
        (void)activeAllocator_->UninitializeSampleAllocator();
        activeAllocator_ = nullptr;
        allocatorInitialized_ = false;
    }
    if (providedAllocator_ != nullptr) {
        providedAllocator_->Release();
        providedAllocator_ = nullptr;
    }
    if (allocator != nullptr) {
        allocator->AddRef();
        providedAllocator_ = allocator;
    }
    return S_OK;
}

HRESULT STDMETHODCALLTYPE MfVcamMediaStream::SetStreamState(MF_STREAM_STATE state) {
    std::lock_guard<std::mutex> lock(mutex_);
    const HRESULT hr = CheckShutdownLocked();
    if (FAILED(hr)) {
        return hr;
    }
    if (state_ == state) {
        return S_OK;
    }
    switch (state) {
        case MF_STREAM_STATE_PAUSED:
            if (state_ != MF_STREAM_STATE_RUNNING) {
                return MF_E_INVALID_STATE_TRANSITION;
            }
            state_ = MF_STREAM_STATE_PAUSED;
            return S_OK;
        case MF_STREAM_STATE_RUNNING:
            return StartInternalLocked(false, nullptr);
        case MF_STREAM_STATE_STOPPED:
            return StopInternalLocked(false);
        default:
            return MF_E_INVALID_STATE_TRANSITION;
    }
}

HRESULT STDMETHODCALLTYPE MfVcamMediaStream::GetStreamState(MF_STREAM_STATE* pState) {
    if (pState == nullptr) {
        return E_POINTER;
    }
    std::lock_guard<std::mutex> lock(mutex_);
    const HRESULT hr = CheckShutdownLocked();
    if (FAILED(hr)) {
        return hr;
    }
    *pState = state_;
    return S_OK;
}

HRESULT STDMETHODCALLTYPE MfVcamMediaStream::RequestSample(IUnknown* pToken) {
    std::lock_guard<std::mutex> lock(mutex_);
    const HRESULT hr = CheckShutdownLocked();
    if (FAILED(hr)) {
        return hr;
    }
    if (state_ != MF_STREAM_STATE_RUNNING) {
        return MF_E_MEDIA_SOURCE_WRONGSTATE;
    }
    return RequestSampleLocked(pToken);
}

HRESULT MfVcamMediaStream::RequestSampleLocked(IUnknown* token) {
    IMFVideoSampleAllocator* allocator = activeAllocator_;
    if (allocator == nullptr || !allocatorInitialized_) {
        const HRESULT hr = EnsureAllocatorLocked(&allocator);
        if (FAILED(hr)) {
            return hr;
        }
    }
    IMFSample* sample = nullptr;
    HRESULT hr = allocator->AllocateSample(&sample);
    if (FAILED(hr)) {
        return hr;
    }
    IMFMediaBuffer* buffer = nullptr;
    hr = sample->GetBufferByIndex(0, &buffer);
    if (FAILED(hr)) {
        sample->Release();
        return hr;
    }

    UINT32 frameWidth = 0;
    UINT32 frameHeight = 0;
    if (FAILED(MFGetAttributeSize(currentMediaType_, MF_MT_FRAME_SIZE, &frameWidth, &frameHeight))) {
        buffer->Release();
        sample->Release();
        return MF_E_INVALIDMEDIATYPE;
    }
    uint32_t outWidth = frameWidth;
    uint32_t outHeight = frameHeight;
    bool written = false;
    IMF2DBuffer2* buffer2d2 = nullptr;
    if (SUCCEEDED(buffer->QueryInterface(IID_PPV_ARGS(&buffer2d2)))) {
        BYTE* scanline0 = nullptr;
        LONG pitch = 0;
        BYTE* bufferStart = nullptr;
        DWORD bufferLength = 0;
        hr = buffer2d2->Lock2DSize(MF2DBuffer_LockFlags_Write, &scanline0, &pitch, &bufferStart, &bufferLength);
        if (SUCCEEDED(hr)) {
            const size_t offset =
                (scanline0 != nullptr && bufferStart != nullptr && scanline0 >= bufferStart)
                    ? static_cast<size_t>(scanline0 - bufferStart)
                    : 0;
            const size_t usableLength =
                static_cast<size_t>(bufferLength) > offset ? static_cast<size_t>(bufferLength) - offset : 0;
            hr = frameSource_.WriteFrame(scanline0, pitch, usableLength, &outWidth, &outHeight);
            buffer2d2->Unlock2D();
            written = SUCCEEDED(hr);
        }
        buffer2d2->Release();
    }
    if (!written) {
        IMF2DBuffer* buffer2d = nullptr;
        if (SUCCEEDED(buffer->QueryInterface(IID_PPV_ARGS(&buffer2d)))) {
            BYTE* scanline0 = nullptr;
            LONG pitch = 0;
            hr = buffer2d->Lock2D(&scanline0, &pitch);
            if (SUCCEEDED(hr)) {
                const size_t length = pitch > 0
                                          ? static_cast<size_t>(pitch) * (frameHeight + frameHeight / 2)
                                          : 0;
                hr = frameSource_.WriteFrame(scanline0, pitch, length, &outWidth, &outHeight);
                buffer2d->Unlock2D();
                written = SUCCEEDED(hr);
            }
            buffer2d->Release();
        }
    }
    if (!written) {
        BYTE* data = nullptr;
        DWORD maxLength = 0;
        DWORD currentLength = 0;
        hr = buffer->Lock(&data, &maxLength, &currentLength);
        if (SUCCEEDED(hr)) {
            hr = frameSource_.WriteFrame(data, static_cast<LONG>(frameWidth), maxLength, &outWidth, &outHeight);
            if (SUCCEEDED(hr)) {
                hr = buffer->SetCurrentLength(frameWidth * frameHeight * 3 / 2);
            }
            buffer->Unlock();
            written = SUCCEEDED(hr);
        }
    }
    buffer->Release();
    if (!written) {
        sample->Release();
        return FAILED(hr) ? hr : E_FAIL;
    }

    hr = sample->SetSampleTime(MFGetSystemTime());
    if (SUCCEEDED(hr)) hr = sample->SetSampleDuration(kFrameDuration100ns);
    if (SUCCEEDED(hr)) hr = sample->SetUINT32(MFSampleExtension_CleanPoint, TRUE);
    if (SUCCEEDED(hr) && token != nullptr) {
        hr = sample->SetUnknown(MFSampleExtension_Token, token);
    }
    if (SUCCEEDED(hr) && eventQueue_ != nullptr) {
        hr = eventQueue_->QueueEventParamUnk(MEMediaSample, GUID_NULL, S_OK, sample);
    }
    sample->Release();
    return hr;
}

}  // namespace vcam_mf
