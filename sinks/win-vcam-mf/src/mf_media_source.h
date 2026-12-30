// FrameServer custom media source for the phone-as-webcam Media Foundation
// virtual camera. Exposes one NV12 capture stream; frames come from the host's
// cross-session file-backed SHM mapping.
#pragma once

#include <atomic>
#include <mutex>

#include <windows.h>
#include <ks.h>
#include <ksmedia.h>
#include <ksproxy.h>
#include <mfapi.h>
#include <mferror.h>
#include <mfidl.h>
#include <mfobjects.h>

#include "mf_media_stream.h"

namespace vcam_mf {

class MfVcamMediaSource final : public IMFMediaSourceEx,
                                public IMFGetService,
                                public IKsControl,
                                public IMFSampleAllocatorControl {
public:
    MfVcamMediaSource();
    virtual ~MfVcamMediaSource();

    MfVcamMediaSource(const MfVcamMediaSource&) = delete;
    MfVcamMediaSource& operator=(const MfVcamMediaSource&) = delete;

    // IUnknown (shared by all implemented interfaces)
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** ppv) override;
    ULONG STDMETHODCALLTYPE AddRef() override;
    ULONG STDMETHODCALLTYPE Release() override;

    // IMFMediaEventGenerator (via IMFMediaSource)
    HRESULT STDMETHODCALLTYPE BeginGetEvent(IMFAsyncCallback* pCallback, IUnknown* punkState) override;
    HRESULT STDMETHODCALLTYPE EndGetEvent(IMFAsyncResult* pResult, IMFMediaEvent** ppEvent) override;
    HRESULT STDMETHODCALLTYPE GetEvent(DWORD dwFlags, IMFMediaEvent** ppEvent) override;
    HRESULT STDMETHODCALLTYPE QueueEvent(MediaEventType met, REFGUID guidExtendedType, HRESULT hrStatus,
                                         const PROPVARIANT* pvValue) override;

    // IMFMediaSource
    HRESULT STDMETHODCALLTYPE GetCharacteristics(DWORD* pdwCharacteristics) override;
    HRESULT STDMETHODCALLTYPE CreatePresentationDescriptor(IMFPresentationDescriptor** ppPresentationDescriptor) override;
    HRESULT STDMETHODCALLTYPE Start(IMFPresentationDescriptor* pPresentationDescriptor, const GUID* pguidTimeFormat,
                                     const PROPVARIANT* pvarStartPosition) override;
    HRESULT STDMETHODCALLTYPE Stop() override;
    HRESULT STDMETHODCALLTYPE Pause() override;
    HRESULT STDMETHODCALLTYPE Shutdown() override;

    // IMFMediaSourceEx
    HRESULT STDMETHODCALLTYPE GetSourceAttributes(IMFAttributes** ppAttributes) override;
    HRESULT STDMETHODCALLTYPE GetStreamAttributes(DWORD dwStreamIdentifier, IMFAttributes** ppAttributes) override;
    HRESULT STDMETHODCALLTYPE SetD3DManager(IUnknown* pManager) override;

    // IMFGetService
    HRESULT STDMETHODCALLTYPE GetService(REFGUID guidService, REFIID riid, LPVOID* ppvObject) override;

    // IKsControl
    HRESULT STDMETHODCALLTYPE KsProperty(PKSPROPERTY pProperty, ULONG ulPropertyLength, LPVOID pPropertyData,
                                         ULONG ulDataLength, ULONG* pBytesReturned) override;
    HRESULT STDMETHODCALLTYPE KsMethod(PKSMETHOD pMethod, ULONG ulMethodLength, LPVOID pMethodData,
                                       ULONG ulDataLength, ULONG* pBytesReturned) override;
    HRESULT STDMETHODCALLTYPE KsEvent(PKSEVENT pEvent, ULONG ulEventLength, LPVOID pEventData, ULONG ulDataLength,
                                      ULONG* pBytesReturned) override;

    // IMFSampleAllocatorControl
    HRESULT STDMETHODCALLTYPE SetDefaultAllocator(DWORD dwOutputStreamID, IUnknown* pAllocator) override;
    HRESULT STDMETHODCALLTYPE GetAllocatorUsage(DWORD dwOutputStreamID, DWORD* pdwInputStreamID,
                                                MFSampleAllocatorUsage* peUsage) override;

    // Non-interface initialization called by MfVcamActivate.
    HRESULT Initialize(IMFAttributes* activateAttributes);

private:
    enum class SourceState { Stopped, Started, Paused, Shutdown };
    HRESULT CheckShutdownLocked() const;

    std::atomic<ULONG> refCount_{1};
    mutable std::mutex mutex_;
    IMFMediaEventQueue* eventQueue_ = nullptr;
    IMFPresentationDescriptor* presentationDescriptor_ = nullptr;
    IMFAttributes* sourceAttributes_ = nullptr;
    MfVcamMediaStream* stream_ = nullptr;
    SourceState state_ = SourceState::Stopped;
    bool shutdown_ = false;
    bool initialized_ = false;
};

}  // namespace vcam_mf
