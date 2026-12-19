// wave_rt_miniport.h - PortCls/WaveRT capture miniport + stream skeleton for
// the phone-as-webcam virtual microphone (x64 Windows 10 2004+ / Windows 11).
//
// ===========================================================================
// WDK VERIFICATION REQUIRED - THIS FILE HAS NOT BEEN COMPILED
// ===========================================================================
// This machine has no WDK (no km\ headers, no portcls.h, no portcls.lib, no
// inf2cat.exe). The declarations below follow the public Microsoft Learn
// PortCls/WaveRT documentation for:
//   IUnknown (kernel COM: QueryInterface/AddRef/Release)
//   IMiniportWaveRT::Init, NewStream, GetDeviceDescription
//   IMiniport::GetDescription, DataRangeIntersection
//   IMiniportWaveRTStream::SetFormat, SetState, GetPosition, GetClockRegister,
//     GetPositionRegister, GetHWLatency, AllocateAudioBuffer, FreeAudioBuffer
//   IMiniportWaveRTStreamNotification::AllocateBufferWithNotification (exact
//     6-parameter signature), FreeBufferWithNotification,
//     RegisterNotificationEvent, UnregisterNotificationEvent
//   IPortWaveRTStream::AllocatePagesForMdl, MapAllocatedPages,
//     UnmapAllocatedPages, FreePagesFromMdl
// Items that still need to be checked against the installed WDK headers, and
// are marked TODO(WDK) in the .cpp files:
//   1. Exact IUnknown method signatures/calling convention (STDMETHODIMP
//      expands to HRESULT or NTSTATUS in kernel headers) and IID_* names.
//   2. IMiniportWaveRT::Init Port parameter type (PPORTWAVERT) and the
//      IPort::Init 5-argument call in driver.cpp.
//   3. The KS filter/pin descriptor (PCFILTER_DESCRIPTOR / PCPIN_DESCRIPTOR)
//      and data-range intersection implementation (placeholders today).
//   4. Whether a notification-event capture stream without
//      IMiniportWaveRTInputStream (Windows 10+) is accepted by the audio
//      engine; if not, implement GetReadPacket as well. Whether a Topology
//      subdevice (KSNODETYPE_MICROPHONE) is also required for an MMDevice
//      capture endpoint.
//   5. Position semantics for capture (KSAUDIO_POSITION PlayOffset vs
//      WriteOffset) and GetClockRegister/GetPositionRegister expectations.
//   6. Kernel C++ allocation helpers in paw_kernel_alloc.h.
// ===========================================================================
#pragma once

#include <ntddk.h>
#include <portcls.h>
#include <ks.h>
#include <ksmedia.h>

#include "paw_audio_shm.h"
#include "paw_pcm_source.h"

// Max miniports registered for one adapter device (one WaveRT filter).
constexpr ULONG kPawMaxMiniports = 1;
constexpr ULONG kPawPoolTag = 'VWAP';  // 'PAWV' in memory byte order

class PawWaveRtStream;

class PawWaveRtMiniport final : public IMiniportWaveRT {
public:
    PawWaveRtMiniport();
    // COM interfaces have no virtual destructor: not an override; instances are
    // destroyed explicitly by PawDeleteObject() from Release().
    ~PawWaveRtMiniport();

    // IUnknown
    STDMETHODIMP QueryInterface(REFIID riid, PVOID* ppv) override;
    STDMETHODIMP_(ULONG) AddRef() override;
    STDMETHODIMP_(ULONG) Release() override;

    // IMiniport
    NTSTATUS GetDescription(PPCFILTER_DESCRIPTOR* Description) override;
    NTSTATUS DataRangeIntersection(ULONG PinId, PKSDATARANGE DataRange,
                                   PKSDATARANGE MatchingDataRange, ULONG OutputBufferLength,
                                   PVOID ResultantFormat,
                                   PULONG ResultantFormatLength) override;

    // IMiniportWaveRT
    NTSTATUS Init(PUNKNOWN UnknownAdapter, PRESOURCELIST ResourceList,
                  PPORTWAVERT Port) override;
    NTSTATUS NewStream(PMINIPORTWAVERTSTREAM* Stream, PPORTWAVERTSTREAM PortStream, ULONG Pin,
                       BOOLEAN Capture, PKSDATAFORMAT DataFormat) override;
    NTSTATUS GetDeviceDescription(PDEVICE_DESCRIPTION DeviceDescription) override;

    // `pcm` is owned by the adapter context and must outlive the miniport.
    // Set once by PawStartDevice before port->Init.
    void SetPcmSource(PawPcmSource* pcm) { pcm_ = pcm; }

    // Single-active-stream gate: PawPcmSource is not thread-safe, so the
    // miniport allows at most one live capture stream at a time.
    bool TryAcquireStream();
    void ReleaseStream();

private:
    LONG refCount_ = 1;
    PawPcmSource* pcm_ = nullptr;  // non-owning
    LONG activeStream_ = 0;
    bool initialised_ = false;
};

class PawWaveRtStream final : public IMiniportWaveRTStreamNotification {
public:
    // Takes ownership of the caller's reference on `miniportUnknown`.
    PawWaveRtStream(PPORTWAVERTSTREAM portStream, PUNKNOWN miniportUnknown,
                    PawWaveRtMiniport* miniport, PawPcmSource* pcm);
    // Not an override (COM interface has no virtual destructor); destroyed
    // explicitly by PawDeleteObject() from Release().
    ~PawWaveRtStream();

    // IUnknown
    STDMETHODIMP QueryInterface(REFIID riid, PVOID* ppv) override;
    STDMETHODIMP_(ULONG) AddRef() override;
    STDMETHODIMP_(ULONG) Release() override;

    // IMiniportWaveRTStream
    NTSTATUS SetFormat(PKSDATAFORMAT DataFormat) override;
    NTSTATUS SetState(KSSTATE State) override;
    NTSTATUS GetPosition(PKSAUDIO_POSITION Position) override;
    NTSTATUS GetClockRegister(KSRTAUDIO_HWREGISTER* Register) override;
    NTSTATUS GetPositionRegister(KSRTAUDIO_HWREGISTER* Register) override;
    VOID GetHWLatency(KSRTAUDIO_HWLATENCY* hwLatency) override;
    NTSTATUS AllocateAudioBuffer(ULONG RequestedSize, PMDL* AudioBufferMdl, ULONG* ActualSize,
                                 ULONG* OffsetFromFirstPage,
                                 MEMORY_CACHING_TYPE* CacheType) override;
    VOID FreeAudioBuffer(PMDL AudioBufferMdl, ULONG BufferSize) override;

    // IMiniportWaveRTStreamNotification
    NTSTATUS AllocateBufferWithNotification(ULONG NotificationCount, ULONG RequestedSize,
                                            PMDL* AudioBufferMdl, ULONG* ActualSize,
                                            ULONG* OffsetFromFirstPage,
                                            MEMORY_CACHING_TYPE* CacheType) override;
    VOID FreeBufferWithNotification(PMDL AudioBufferMdl, ULONG BufferSize) override;
    NTSTATUS RegisterNotificationEvent(PKEVENT NotificationEvent) override;
    NTSTATUS UnregisterNotificationEvent(PKEVENT NotificationEvent) override;

private:
    static VOID StreamThreadProc(PVOID context);
    void WorkerLoop();
    void FillPacket();
    void SignalEvents();
    void StopWorker();
    bool StartWorker();
    void ReleaseBuffer();

    LONG refCount_ = 1;
    PPORTWAVERTSTREAM portStream_ = nullptr;
    PUNKNOWN miniportUnknown_ = nullptr;
    PawWaveRtMiniport* miniport_ = nullptr;
    PawPcmSource* pcm_ = nullptr;

    KSPIN_LOCK lock_ = 0;
    KEVENT stopEvent_;
    PKEVENT events_[2] = {nullptr, nullptr};
    PETHREAD threadObject_ = nullptr;  // referenced thread object, waited on in StopWorker
    volatile LONG stopRequested_ = 0;

    // Cyclic buffer owned/allocated by this miniport, mapped in kernel VA so
    // the software capture worker can fill it (there is no DMA hardware).
    PMDL bufferMdl_ = nullptr;
    ULONG bufferSize_ = 0;          // written by SetState-level calls only
    volatile LONG bufferBytesAtomic_ = 0;  // snapshot for DISPATCH_LEVEL GetPosition
    uint8_t* bufferVa_ = nullptr;

    KSSTATE state_ = KSSTATE_STOP;
    bool formatSet_ = false;
    ULONG notificationCount_ = 0;
    ULONG packetBytes_ = 0;
    ULONG packetIndex_ = 0;
    ULONG bytesPerFrame_ = paw_audio::kBytesPerFrame;
    // Monotonic byte count produced since the last transition to RUN.
    volatile LONG64 bytesProduced_ = 0;
};
