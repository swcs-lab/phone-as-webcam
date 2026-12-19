// Single NV12 video capture stream for the Media Foundation virtual camera.
#pragma once

#include <atomic>
#include <mutex>
#include <string>

#include <windows.h>
#include <mfapi.h>
#include <mferror.h>
#include <mfidl.h>
#include <mfobjects.h>

#include "frame_source.h"

namespace vcam_mf {

class MfVcamMediaSource;

class MfVcamMediaStream final : public IMFMediaStream2 {
public:
    MfVcamMediaStream();
    ~MfVcamMediaStream();

    MfVcamMediaStream(const MfVcamMediaStream&) = delete;
    MfVcamMediaStream& operator=(const MfVcamMediaStream&) = delete;

    // IUnknown
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** ppv) override;
    ULONG STDMETHODCALLTYPE AddRef() override;
    ULONG STDMETHODCALLTYPE Release() override;

    // IMFMediaEventGenerator
    HRESULT STDMETHODCALLTYPE BeginGetEvent(IMFAsyncCallback* pCallback, IUnknown* punkState) override;
    HRESULT STDMETHODCALLTYPE EndGetEvent(IMFAsyncResult* pResult, IMFMediaEvent** ppEvent) override;
    HRESULT STDMETHODCALLTYPE GetEvent(DWORD dwFlags, IMFMediaEvent** ppEvent) override;
    HRESULT STDMETHODCALLTYPE QueueEvent(MediaEventType met, REFGUID guidExtendedType, HRESULT hrStatus,
                                         const PROPVARIANT* pvValue) override;

    // IMFMediaStream
    HRESULT STDMETHODCALLTYPE GetMediaSource(IMFMediaSource** ppMediaSource) override;
    HRESULT STDMETHODCALLTYPE GetStreamDescriptor(IMFStreamDescriptor** ppStreamDescriptor) override;
    HRESULT STDMETHODCALLTYPE RequestSample(IUnknown* pToken) override;

    // IMFMediaStream2
    HRESULT STDMETHODCALLTYPE SetStreamState(MF_STREAM_STATE state) override;
    HRESULT STDMETHODCALLTYPE GetStreamState(MF_STREAM_STATE* pState) override;

    // Internal non-interface methods used by MfVcamMediaSource.
    HRESULT Initialize(MfVcamMediaSource* parent, DWORD streamId);
    HRESULT Start(IMFMediaType* mediaType);
    HRESULT Stop(bool sendEvent);
    void Shutdown();
    HRESULT SetSampleAllocator(IMFVideoSampleAllocator* allocator);
    HRESULT GetAttributes(IMFAttributes** ppAttributes);
    static bool IsSupportedMediaType(IMFMediaType* mediaType, uint32_t* width, uint32_t* height);

private:
    HRESULT CheckShutdownLocked() const;
    HRESULT StartInternalLocked(bool sendEvent, IMFMediaType* newMediaType);
    HRESULT StopInternalLocked(bool sendEvent);
    HRESULT EnsureAllocatorLocked(IMFVideoSampleAllocator** outAllocator);
    HRESULT RequestSampleLocked(IUnknown* token);

    std::atomic<ULONG> refCount_{1};
    mutable std::mutex mutex_;
    IMFMediaSourceEx* parent_ = nullptr;  // strong reference, released on Shutdown
    IMFMediaEventQueue* eventQueue_ = nullptr;
    IMFAttributes* attributes_ = nullptr;
    IMFStreamDescriptor* streamDescriptor_ = nullptr;
    IMFMediaType* currentMediaType_ = nullptr;
    IMFVideoSampleAllocator* providedAllocator_ = nullptr;
    IMFVideoSampleAllocator* ownAllocator_ = nullptr;
    IMFVideoSampleAllocator* activeAllocator_ = nullptr;
    FrameSource frameSource_;
    DWORD streamId_ = 0;
    MF_STREAM_STATE state_ = MF_STREAM_STATE_STOPPED;
    bool shutdown_ = false;
    bool allocatorInitialized_ = false;
};

}  // namespace vcam_mf
