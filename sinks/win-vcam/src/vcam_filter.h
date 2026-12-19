// DirectShow video capture source filter: "phone-as-webcam Virtual Camera".
//
// The filter exposes one output pin ("Output") that delivers uncompressed
// 30 fps frames converted from the host's triple-buffered NV12 shared memory.
// When the host mapping is unavailable (absent, lock held by another reader,
// corrupt) the pin delivers limited-range black frames and periodically retries.
#pragma once

#include <atomic>
#include <chrono>
#include <condition_variable>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

#include <windows.h>
#include <dshow.h>
#include <uuids.h>

#include "vcam_caps.h"
#include "vcam_convert.h"
#include "vcam_guids.h"
#include "vcam_shm.h"

namespace vcam {

extern std::atomic<LONG> g_cObjects;

class VcamFilter;

class VcamPin final : public IPin, public IAMStreamConfig, public IKsPropertySet {
public:
    explicit VcamPin(VcamFilter* owner);
    ~VcamPin();

    VcamPin(const VcamPin&) = delete;
    VcamPin& operator=(const VcamPin&) = delete;

    // IUnknown. Lifetime is delegated to the owning filter; the pin is created
    // and destroyed together with the filter.
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** ppvObject) override;
    ULONG STDMETHODCALLTYPE AddRef() override;
    ULONG STDMETHODCALLTYPE Release() override;

    // IPin
    HRESULT STDMETHODCALLTYPE Connect(IPin* pReceivePin, const AM_MEDIA_TYPE* pmt) override;
    HRESULT STDMETHODCALLTYPE ReceiveConnection(IPin* pConnector, const AM_MEDIA_TYPE* pmt) override;
    HRESULT STDMETHODCALLTYPE Disconnect() override;
    HRESULT STDMETHODCALLTYPE ConnectedTo(IPin** pPin) override;
    HRESULT STDMETHODCALLTYPE ConnectionMediaType(AM_MEDIA_TYPE* pmt) override;
    HRESULT STDMETHODCALLTYPE QueryPinInfo(PIN_INFO* pInfo) override;
    HRESULT STDMETHODCALLTYPE QueryDirection(PIN_DIRECTION* pPinDir) override;
    HRESULT STDMETHODCALLTYPE QueryId(LPWSTR* Id) override;
    HRESULT STDMETHODCALLTYPE QueryAccept(const AM_MEDIA_TYPE* pmt) override;
    HRESULT STDMETHODCALLTYPE EnumMediaTypes(IEnumMediaTypes** ppEnum) override;
    HRESULT STDMETHODCALLTYPE QueryInternalConnections(IPin** apPin, ULONG* nPin) override;
    HRESULT STDMETHODCALLTYPE EndOfStream() override;
    HRESULT STDMETHODCALLTYPE BeginFlush() override;
    HRESULT STDMETHODCALLTYPE EndFlush() override;
    HRESULT STDMETHODCALLTYPE NewSegment(REFERENCE_TIME tStart, REFERENCE_TIME tStop, double dRate) override;

    // IAMStreamConfig
    HRESULT STDMETHODCALLTYPE SetFormat(AM_MEDIA_TYPE* pmt) override;
    HRESULT STDMETHODCALLTYPE GetFormat(AM_MEDIA_TYPE** ppmt) override;
    HRESULT STDMETHODCALLTYPE GetNumberOfCapabilities(int* piCount, int* piSize) override;
    HRESULT STDMETHODCALLTYPE GetStreamCaps(int iIndex, AM_MEDIA_TYPE** ppmt, BYTE* pSCC) override;

    // IKsPropertySet (exposes AMPROPERTY_PIN_CATEGORY = PIN_CATEGORY_CAPTURE)
    HRESULT STDMETHODCALLTYPE Set(REFGUID guidPropSet, DWORD dwID, void* pInstanceData, DWORD cbInstanceData,
                                 void* pPropData, DWORD cbPropData) override;
    HRESULT STDMETHODCALLTYPE Get(REFGUID guidPropSet, DWORD dwPropID, void* pInstanceData, DWORD cbInstanceData,
                                  void* pPropData, DWORD cbPropData, DWORD* pcbReturned) override;
    HRESULT STDMETHODCALLTYPE QuerySupported(REFGUID guidPropSet, DWORD dwPropID, DWORD* pSupport) override;

    // Filter-facing streaming control.
    HRESULT Run();
    HRESULT Pause();
    HRESULT Stop();
    HRESULT GetState(DWORD milliseconds, FILTER_STATE* state);
    void Shutdown();

private:
    enum class ValidateResult {
        Ok,
        NotAccepted,
    };

    ValidateResult ValidateMediaType(const AM_MEDIA_TYPE* pmt, VideoProfile* out) const;
    HRESULT DisconnectLocked();
    HRESULT BeginFromStoppedLocked(FILTER_STATE target);
    void StopStreamingLocked();
    void ResetCaptureEngineLocked();
    void ClearActiveTypeLocked();

    void StreamingThread();
    void StreamingThreadMain();
    HRESULT DeliverOneSample(IMemInputPin* input, IMemAllocator* allocator, const FrameFormat& format,
                             uint64_t frameIndex, bool preroll);
    void RefreshShmFrame();

    VcamFilter* owner_ = nullptr;
    std::wstring shmName_;

    // apiMutex_ serializes Connect/Disconnect/SetFormat/Run/Pause/Stop/Shutdown.
    // It is never held while the streaming thread runs waits or delivers data,
    // except during Stop() which joins the thread.
    mutable std::mutex apiMutex_;
    mutable std::mutex stateMutex_;
    mutable std::mutex connectionMutex_;
    // bufferMutex_ guards the GetBuffer handshake with Stop(): the streaming
    // thread marks inGetBuffer_ around allocator->GetBuffer(), and Stop()
    // decommits the allocator only while inGetBuffer_ is true, so Decommit can
    // never free memory under a sample that the thread is still using.
    mutable std::mutex bufferMutex_;
    std::condition_variable stateCv_;

    FILTER_STATE state_ = State_Stopped;
    bool stopRequested_ = false;
    bool prerollDelivered_ = false;
    bool inGetBuffer_ = false;
    bool stopForBuffer_ = false;
    std::thread thread_;

    // Connection state (guarded by connectionMutex_ for external accessors;
    // the streaming thread snapshots these before it starts delivering).
    IPin* connectedPin_ = nullptr;
    IMemInputPin* inputPin_ = nullptr;
    IMemAllocator* allocator_ = nullptr;
    FrameFormat activeFormat_{};
    AM_MEDIA_TYPE activeType_{};
    bool hasActiveType_ = false;
    FrameFormat preferredFormat_{kDefaultProfile.format};

    // Capture engine; only touched by the streaming thread while it is
    // running, and by Stop/Start/Shutdown after the thread has been joined.
    ShmReader shm_;
    std::vector<uint8_t> nv12_;
    uint32_t sourceWidth_ = 0;
    uint32_t sourceHeight_ = 0;
    std::chrono::steady_clock::time_point nextShmOpenAttempt_{};
    std::chrono::steady_clock::time_point nextBackingCheck_{};
};

class VcamFilter final : public IBaseFilter, public IAMFilterMiscFlags {
public:
    VcamFilter();

    // IUnknown
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** ppvObject) override;
    ULONG STDMETHODCALLTYPE AddRef() override;
    ULONG STDMETHODCALLTYPE Release() override;

    // IAMFilterMiscFlags
    ULONG STDMETHODCALLTYPE GetMiscFlags() override { return AM_FILTER_MISC_FLAGS_IS_SOURCE; }

    // IPersist
    HRESULT STDMETHODCALLTYPE GetClassID(CLSID* pClassID) override;

    // IMediaFilter
    HRESULT STDMETHODCALLTYPE Stop() override;
    HRESULT STDMETHODCALLTYPE Pause() override;
    HRESULT STDMETHODCALLTYPE Run(REFERENCE_TIME tStart) override;
    HRESULT STDMETHODCALLTYPE GetState(DWORD dwMilliseconds, FILTER_STATE* State) override;
    HRESULT STDMETHODCALLTYPE SetSyncSource(IReferenceClock* pClock) override;
    HRESULT STDMETHODCALLTYPE GetSyncSource(IReferenceClock** ppClock) override;

    // IBaseFilter
    HRESULT STDMETHODCALLTYPE EnumPins(IEnumPins** ppEnum) override;
    HRESULT STDMETHODCALLTYPE FindPin(LPCWSTR Id, IPin** ppPin) override;
    HRESULT STDMETHODCALLTYPE QueryFilterInfo(FILTER_INFO* pInfo) override;
    HRESULT STDMETHODCALLTYPE JoinFilterGraph(IFilterGraph* pGraph, LPCWSTR pName) override;
    HRESULT STDMETHODCALLTYPE QueryVendorInfo(LPWSTR* pVendorInfo) override;

    // Internal accessor used by the pin enumerator.
    VcamPin* pin() const { return pin_; }

private:
    ~VcamFilter();

    std::atomic<ULONG> refCount_{1};
    VcamPin* pin_ = nullptr;

    std::mutex graphMutex_;
    IFilterGraph* graph_ = nullptr;  // not reference counted (per IBaseFilter)
    std::wstring filterName_;

    std::mutex clockMutex_;
    IReferenceClock* clock_ = nullptr;
};

class VcamClassFactory final : public IClassFactory {
public:
    VcamClassFactory();

    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID riid, void** ppvObject) override;
    ULONG STDMETHODCALLTYPE AddRef() override;
    ULONG STDMETHODCALLTYPE Release() override;

    HRESULT STDMETHODCALLTYPE CreateInstance(IUnknown* pUnkOuter, REFIID riid, void** ppvObject) override;
    HRESULT STDMETHODCALLTYPE LockServer(BOOL fLock) override;

private:
    ~VcamClassFactory() = default;

    std::atomic<ULONG> refCount_{1};
};

}  // namespace vcam
