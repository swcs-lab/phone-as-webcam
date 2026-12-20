#include "wave_rt_miniport.h"

#include "paw_audio_shm.h"
#include "paw_kernel_alloc.h"

// See the WDK VERIFICATION REQUIRED block in wave_rt_miniport.h. Every method
// below that touches portcls/ks/kernel internals is marked TODO(WDK) where its
// exact contract still needs to be confirmed against the installed WDK headers.

namespace {

// Maximum cyclic buffer accepted from the audio engine (1 MiB ~ 5.4 s of
// 48 kHz mono 16-bit). Bounded to keep allocations predictable.
constexpr ULONG kMaxWaveRtBufferBytes = 1024u * 1024u;

// Number of notification events the port may register (NotificationCount 1/2).
constexpr size_t kMaxNotificationEvents = 2;

constexpr ULONG kPawAdcNodeId = 0;

// Capture streaming format range: 48 kHz mono 16-bit PCM only.
KSDATARANGE_AUDIO g_PawCaptureDataRange = {
    {sizeof(KSDATARANGE_AUDIO), 0, 0, 0,
     {STATICGUIDOF(KSDATAFORMAT_TYPE_AUDIO)},
     {STATICGUIDOF(KSDATAFORMAT_SUBTYPE_PCM)},
     {STATICGUIDOF(KSDATAFORMAT_SPECIFIER_WAVEFORMATEX)}},
    paw_audio::kChannels,
    paw_audio::kBitsPerSample,
    paw_audio::kBitsPerSample,
    paw_audio::kSampleRate,
    paw_audio::kSampleRate
};

PKSDATARANGE g_PawCaptureDataRanges[] = {
    reinterpret_cast<PKSDATARANGE>(&g_PawCaptureDataRange)
};

KSDATARANGE g_PawBridgeDataRange = {
    {sizeof(KSDATARANGE), 0, 0, 0,
     {STATICGUIDOF(KSDATAFORMAT_TYPE_AUDIO)},
     {STATICGUIDOF(KSDATAFORMAT_SUBTYPE_ANALOG)},
     {STATICGUIDOF(KSDATAFORMAT_SPECIFIER_NONE)}}
};

PKSDATARANGE g_PawBridgeDataRanges[] = {
    &g_PawBridgeDataRange
};

// Pin 0 is the bridge from the topology filter; pin 1 is the host capture pin.
PCPIN_DESCRIPTOR g_PawWavePins[] = {
    {
        0, 0, 0, nullptr,
        {
            0, nullptr,
            0, nullptr,
            RTL_NUMBER_OF(g_PawBridgeDataRanges), g_PawBridgeDataRanges,
            KSPIN_DATAFLOW_IN,
            KSPIN_COMMUNICATION_NONE,
            &KSCATEGORY_AUDIO,
            nullptr,
            {0}
        }
    },
    {
        1, 1, 0, nullptr,
        {
            0, nullptr,
            0, nullptr,
            RTL_NUMBER_OF(g_PawCaptureDataRanges), g_PawCaptureDataRanges,
            KSPIN_DATAFLOW_OUT,
            KSPIN_COMMUNICATION_SINK,
            &KSCATEGORY_AUDIO,
            &KSAUDFNAME_RECORDING_CONTROL,
            {0}
        }
    }
};

PCNODE_DESCRIPTOR g_PawWaveNodes[] = {
    {0, nullptr, &KSNODETYPE_ADC, nullptr}
};

PCCONNECTION_DESCRIPTOR g_PawWaveConnections[] = {
    {PCFILTER_NODE, kPawWaveBridgePinId, kPawAdcNodeId, 1},
    {kPawAdcNodeId, 0, PCFILTER_NODE, kPawCapturePinId}
};

const GUID g_PawWaveCategories[] = {
    STATICGUIDOF(KSCATEGORY_AUDIO),
    STATICGUIDOF(KSCATEGORY_CAPTURE),
    STATICGUIDOF(KSCATEGORY_REALTIME)
};

PCFILTER_DESCRIPTOR g_PawFilterDescriptor = {
    0,
    nullptr,
    sizeof(PCPIN_DESCRIPTOR), RTL_NUMBER_OF(g_PawWavePins), g_PawWavePins,
    sizeof(PCNODE_DESCRIPTOR), RTL_NUMBER_OF(g_PawWaveNodes), g_PawWaveNodes,
    RTL_NUMBER_OF(g_PawWaveConnections), g_PawWaveConnections,
    RTL_NUMBER_OF(g_PawWaveCategories), g_PawWaveCategories
};

bool IsSupportedFormat(const KSDATAFORMAT* dataFormat) {
    if (dataFormat == nullptr || dataFormat->FormatSize < sizeof(KSDATAFORMAT_WAVEFORMATEX)) {
        return false;
    }
    // TODO(WDK): confirm KSDATAFORMAT member names (MajorFormat, SubFormat,
    // Specifier) and GUID comparison helpers with ks.h.
    if (!IsEqualGUID(dataFormat->MajorFormat, KSDATAFORMAT_TYPE_AUDIO) ||
        !IsEqualGUID(dataFormat->SubFormat, KSDATAFORMAT_SUBTYPE_PCM) ||
        !IsEqualGUID(dataFormat->Specifier, KSDATAFORMAT_SPECIFIER_WAVEFORMATEX)) {
        return false;
    }
    const auto* ksFormat = reinterpret_cast<const KSDATAFORMAT_WAVEFORMATEX*>(dataFormat);
    const WAVEFORMATEX* waveFormat = &ksFormat->WaveFormatEx;
    if (waveFormat->nChannels != paw_audio::kChannels ||
        waveFormat->nSamplesPerSec != paw_audio::kSampleRate ||
        waveFormat->wBitsPerSample != paw_audio::kBitsPerSample ||
        waveFormat->nBlockAlign != paw_audio::kBytesPerFrame ||
        waveFormat->nAvgBytesPerSec != paw_audio::kSampleRate * paw_audio::kBytesPerFrame) {
        return false;
    }
    if (waveFormat->wFormatTag == WAVE_FORMAT_PCM) {
        return true;
    }
    // Windows Audio Engine commonly negotiates WAVE_FORMAT_EXTENSIBLE even for
    // plain PCM. Accept it only when the subformat is PCM and the container is
    // exactly 16-bit mono 48 kHz.
    if (waveFormat->wFormatTag != WAVE_FORMAT_EXTENSIBLE) {
        return false;
    }
    // KSDATAFORMAT_WAVEFORMATEX carries tail padding, so compare against the
    // dedicated KS extensible size (sizeof(WAVEFORMATEX)=18 due to pack(1),
    // sizeof(WAVEFORMATEXTENSIBLE)=40, KSDATAFORMAT_WAVEFORMATEXTENSIBLE is 104).
    if (waveFormat->cbSize < (sizeof(WAVEFORMATEXTENSIBLE) - sizeof(WAVEFORMATEX)) ||
        dataFormat->FormatSize < sizeof(KSDATAFORMAT_WAVEFORMATEXTENSIBLE)) {
        return false;
    }
    const auto* extensible = reinterpret_cast<const WAVEFORMATEXTENSIBLE*>(waveFormat);
    if (extensible->Samples.wValidBitsPerSample != paw_audio::kBitsPerSample) {
        return false;
    }
    // Mono: accept front-center, the generic mono mask, or zero.
    const DWORD mask = extensible->dwChannelMask;
    if (mask != 0 && mask != SPEAKER_FRONT_CENTER) {
        return false;
    }
    return IsEqualGUID(extensible->SubFormat, KSDATAFORMAT_SUBTYPE_PCM) ? true : false;
}

}  // namespace

// ---------------------------------------------------------------------------
// PawWaveRtMiniport
// ---------------------------------------------------------------------------

PawWaveRtMiniport::PawWaveRtMiniport() = default;

PawWaveRtMiniport::~PawWaveRtMiniport() = default;

STDMETHODIMP_(ULONG) PawWaveRtMiniport::AddRef() {
    return static_cast<ULONG>(InterlockedIncrement(&refCount_));
}

STDMETHODIMP_(ULONG) PawWaveRtMiniport::Release() {
    const LONG count = InterlockedDecrement(&refCount_);
    if (count <= 0) {
        PawDeleteObject(this, kPawPoolTag);
        return 0;
    }
    return static_cast<ULONG>(count);
}

STDMETHODIMP PawWaveRtMiniport::QueryInterface(REFIID riid, PVOID* ppv) {
    if (ppv == nullptr) {
        return STATUS_INVALID_PARAMETER;
    }
    *ppv = nullptr;
    // TODO(WDK): confirm IID_IMiniport / IID_IMiniportWaveRT names and that
    // STDMETHODIMP matches the kernel IUnknown return type (NTSTATUS/HRESULT).
    if (IsEqualGUID(riid, IID_IUnknown) || IsEqualGUID(riid, IID_IMiniport) ||
        IsEqualGUID(riid, IID_IMiniportWaveRT)) {
        *ppv = static_cast<IMiniportWaveRT*>(this);
        AddRef();
        return STATUS_SUCCESS;
    }
    return STATUS_NOINTERFACE;
}

bool PawWaveRtMiniport::TryAcquireStream() {
    return InterlockedCompareExchange(&activeStream_, 1, 0) == 0;
}

void PawWaveRtMiniport::ReleaseStream() { InterlockedExchange(&activeStream_, 0); }

NTSTATUS PawWaveRtMiniport::GetDescription(PPCFILTER_DESCRIPTOR* Description) {
    if (Description == nullptr) {
        return STATUS_INVALID_PARAMETER;
    }
    *Description = &g_PawFilterDescriptor;
    return STATUS_SUCCESS;
}

NTSTATUS PawWaveRtMiniport::DataRangeIntersection(ULONG PinId, PKSDATARANGE DataRange,
                                                  PKSDATARANGE MatchingDataRange,
                                                  ULONG OutputBufferLength, PVOID ResultantFormat,
                                                  PULONG ResultantFormatLength) {
    if (DataRange == nullptr || MatchingDataRange == nullptr ||
        ResultantFormatLength == nullptr) {
        return STATUS_INVALID_PARAMETER;
    }
    if (PinId != kPawCapturePinId) {
        return STATUS_NOT_IMPLEMENTED;
    }
    if (DataRange->FormatSize < sizeof(KSDATAFORMAT)) {
        return STATUS_NO_MATCH;
    }
    const auto matches_or_wildcard = [](const GUID& actual, const GUID& expected) {
        return IsEqualGUIDAligned(actual, expected) ||
               IsEqualGUIDAligned(actual, GUID_NULL);
    };
    if (!matches_or_wildcard(DataRange->MajorFormat, KSDATAFORMAT_TYPE_AUDIO) ||
        !matches_or_wildcard(DataRange->SubFormat, KSDATAFORMAT_SUBTYPE_PCM) ||
        !matches_or_wildcard(DataRange->Specifier, KSDATAFORMAT_SPECIFIER_WAVEFORMATEX)) {
        return STATUS_NO_MATCH;
    }
    if (DataRange->FormatSize >= sizeof(KSDATARANGE_AUDIO)) {
        const auto* requested = reinterpret_cast<const KSDATARANGE_AUDIO*>(DataRange);
        if (requested->MaximumChannels < paw_audio::kChannels ||
            requested->MinimumBitsPerSample > paw_audio::kBitsPerSample ||
            requested->MaximumBitsPerSample < paw_audio::kBitsPerSample ||
            requested->MinimumSampleFrequency > paw_audio::kSampleRate ||
            requested->MaximumSampleFrequency < paw_audio::kSampleRate) {
            return STATUS_NO_MATCH;
        }
    } else if (!IsEqualGUIDAligned(DataRange->SubFormat, GUID_NULL) &&
               !IsEqualGUIDAligned(DataRange->Specifier, GUID_NULL)) {
        // A WAVEFORMATEX/EXTENSIBLE request needs the full audio range fields.
        return STATUS_NO_MATCH;
    }

    constexpr ULONG kRequiredSize = sizeof(KSDATAFORMAT_WAVEFORMATEXTENSIBLE);
    *ResultantFormatLength = kRequiredSize;
    if (OutputBufferLength == 0) {
        return STATUS_BUFFER_OVERFLOW;
    }
    if (ResultantFormat == nullptr) {
        return STATUS_INVALID_PARAMETER;
    }
    if (OutputBufferLength < kRequiredSize) {
        return STATUS_BUFFER_TOO_SMALL;
    }

    auto* format = static_cast<PKSDATAFORMAT_WAVEFORMATEXTENSIBLE>(ResultantFormat);
    RtlZeroMemory(format, kRequiredSize);
    format->DataFormat.FormatSize = kRequiredSize;
    format->DataFormat.MajorFormat = KSDATAFORMAT_TYPE_AUDIO;
    format->DataFormat.SubFormat = KSDATAFORMAT_SUBTYPE_PCM;
    format->DataFormat.Specifier = KSDATAFORMAT_SPECIFIER_WAVEFORMATEX;
    format->DataFormat.SampleSize = paw_audio::kBytesPerFrame;
    format->DataFormat.Reserved = 0;
    format->WaveFormatExt.Format.wFormatTag = WAVE_FORMAT_EXTENSIBLE;
    format->WaveFormatExt.Format.nChannels = static_cast<WORD>(paw_audio::kChannels);
    format->WaveFormatExt.Format.nSamplesPerSec = paw_audio::kSampleRate;
    format->WaveFormatExt.Format.wBitsPerSample =
        static_cast<WORD>(paw_audio::kBitsPerSample);
    format->WaveFormatExt.Format.nBlockAlign =
        static_cast<WORD>(paw_audio::kBytesPerFrame);
    format->WaveFormatExt.Format.nAvgBytesPerSec =
        paw_audio::kSampleRate * paw_audio::kBytesPerFrame;
    format->WaveFormatExt.Format.cbSize =
        static_cast<WORD>(sizeof(WAVEFORMATEXTENSIBLE) - sizeof(WAVEFORMATEX));
    format->WaveFormatExt.Samples.wValidBitsPerSample =
        static_cast<WORD>(paw_audio::kBitsPerSample);
    format->WaveFormatExt.dwChannelMask = SPEAKER_FRONT_CENTER;
    format->WaveFormatExt.SubFormat = KSDATAFORMAT_SUBTYPE_PCM;
    return STATUS_SUCCESS;
}

NTSTATUS PawWaveRtMiniport::Init(PUNKNOWN UnknownAdapter, PRESOURCELIST ResourceList,
                                 PPORTWAVERT Port) {
    // TODO(WDK): confirm IMiniportWaveRT::Init parameter types (UnknownAdapter
    // may be NULL per IPort::Init; Port is IPortWaveRT). The port driver owns a
    // reference to this miniport; we deliberately do NOT AddRef Port to avoid
    // a port <-> miniport reference cycle. The Port pointer is not retained.
    UNREFERENCED_PARAMETER(UnknownAdapter);
    if (ResourceList == nullptr || Port == nullptr) {
        return STATUS_INVALID_PARAMETER;
    }
    if (initialised_) {
        return STATUS_SUCCESS;
    }
    initialised_ = true;
    return STATUS_SUCCESS;
}

NTSTATUS PawWaveRtMiniport::NewStream(PMINIPORTWAVERTSTREAM* Stream,
                                      PPORTWAVERTSTREAM PortStream, ULONG Pin, BOOLEAN Capture,
                                      PKSDATAFORMAT DataFormat) {
    if (Stream == nullptr) {
        return STATUS_INVALID_PARAMETER;
    }
    *Stream = nullptr;
    if (PortStream == nullptr || DataFormat == nullptr) {
        return STATUS_INVALID_PARAMETER;
    }
    if (!initialised_ || pcm_ == nullptr) {
        return STATUS_DEVICE_NOT_READY;
    }
    if (!Capture || Pin != kPawCapturePinId) {
        return STATUS_INVALID_PARAMETER;
    }
    if (!IsSupportedFormat(DataFormat)) {
        return STATUS_INVALID_PARAMETER;
    }
    // PawPcmSource is single-threaded; allow only one capture stream at a
    // time. Second concurrent clients get a clean failure, not a data race.
    if (!TryAcquireStream()) {
        return STATUS_UNSUCCESSFUL;
    }

    PUNKNOWN miniportUnknown = nullptr;
    NTSTATUS status = QueryInterface(IID_IUnknown, reinterpret_cast<PVOID*>(&miniportUnknown));
    if (!NT_SUCCESS(status) || miniportUnknown == nullptr) {
        ReleaseStream();
        return NT_SUCCESS(status) ? STATUS_NOINTERFACE : status;
    }

    auto* stream = PawNewObject<PawWaveRtStream>(POOL_FLAG_NON_PAGED, kPawPoolTag, PortStream,
                                                 miniportUnknown, this, pcm_);
    if (stream == nullptr) {
        miniportUnknown->Release();
        ReleaseStream();
        return STATUS_INSUFFICIENT_RESOURCES;
    }
    // The stream now owns the miniportUnknown reference (and releases the
    // stream slot when it is destroyed), on both success and failure.
    status = stream->QueryInterface(IID_IMiniportWaveRTStream, reinterpret_cast<PVOID*>(Stream));
    stream->Release();
    if (!NT_SUCCESS(status)) {
        *Stream = nullptr;
    }
    return status;
}

NTSTATUS PawWaveRtMiniport::GetDeviceDescription(PDEVICE_DESCRIPTION DeviceDescription) {
    if (DeviceDescription == nullptr) {
        return STATUS_INVALID_PARAMETER;
    }
    // TODO(WDK): confirm DEVICE_DESCRIPTION fields for a virtual (non-DMA)
    // WaveRT subdevice against the installed WDK; the port driver expects a
    // valid description when queried.
    RtlZeroMemory(DeviceDescription, sizeof(*DeviceDescription));
    DeviceDescription->Version = DEVICE_DESCRIPTION_VERSION;
    DeviceDescription->Master = TRUE;
    DeviceDescription->ScatterGather = TRUE;
    DeviceDescription->Dma32BitAddresses = FALSE;
    DeviceDescription->Dma64BitAddresses = TRUE;
    DeviceDescription->InterfaceType = PNPBus;
    DeviceDescription->DmaWidth = Width32Bits;
    DeviceDescription->DmaSpeed = Compatible;
    DeviceDescription->MaximumLength = kMaxWaveRtBufferBytes;
    return STATUS_SUCCESS;
}

// ---------------------------------------------------------------------------
// PawWaveRtStream
// ---------------------------------------------------------------------------

PawWaveRtStream::PawWaveRtStream(PPORTWAVERTSTREAM portStream, PUNKNOWN miniportUnknown,
                                 PawWaveRtMiniport* miniport, PawPcmSource* pcm)
    : portStream_(portStream),
      miniportUnknown_(miniportUnknown),
      miniport_(miniport),
      pcm_(pcm) {
    KeInitializeSpinLock(&lock_);
    KeInitializeEvent(&stopEvent_, NotificationEvent, FALSE);
    if (portStream_ != nullptr) {
        portStream_->AddRef();
    }
    // miniportUnknown_ reference is taken over from NewStream (no extra AddRef).
}

PawWaveRtStream::~PawWaveRtStream() {
    StopWorker();
    ReleaseBuffer();
    if (portStream_ != nullptr) {
        portStream_->Release();
        portStream_ = nullptr;
    }
    // Release the stream slot on the miniport BEFORE dropping our reference to
    // it: if that reference is the last one, Release() frees the miniport.
    if (miniport_ != nullptr) {
        miniport_->ReleaseStream();
        miniport_ = nullptr;
    }
    if (miniportUnknown_ != nullptr) {
        miniportUnknown_->Release();
        miniportUnknown_ = nullptr;
    }
}

STDMETHODIMP_(ULONG) PawWaveRtStream::AddRef() {
    return static_cast<ULONG>(InterlockedIncrement(&refCount_));
}

STDMETHODIMP_(ULONG) PawWaveRtStream::Release() {
    const LONG count = InterlockedDecrement(&refCount_);
    if (count <= 0) {
        PawDeleteObject(this, kPawPoolTag);
        return 0;
    }
    return static_cast<ULONG>(count);
}

STDMETHODIMP PawWaveRtStream::QueryInterface(REFIID riid, PVOID* ppv) {
    if (ppv == nullptr) {
        return STATUS_INVALID_PARAMETER;
    }
    *ppv = nullptr;
    // TODO(WDK): confirm IID_IMiniportWaveRTStream /
    // IID_IMiniportWaveRTStreamNotification and the interface hierarchy.
    if (IsEqualGUID(riid, IID_IUnknown) || IsEqualGUID(riid, IID_IMiniportWaveRTStream)) {
        *ppv = static_cast<IMiniportWaveRTStream*>(this);
        AddRef();
        return STATUS_SUCCESS;
    }
    if (IsEqualGUID(riid, IID_IMiniportWaveRTStreamNotification)) {
        *ppv = static_cast<IMiniportWaveRTStreamNotification*>(this);
        AddRef();
        return STATUS_SUCCESS;
    }
    return STATUS_NOINTERFACE;
}

NTSTATUS PawWaveRtStream::SetFormat(PKSDATAFORMAT DataFormat) {
    if (DataFormat == nullptr) {
        return STATUS_INVALID_PARAMETER;
    }
    if (state_ != KSSTATE_STOP) {
        // The format cannot change while the stream is running.
        return STATUS_INVALID_PARAMETER;
    }
    if (!IsSupportedFormat(DataFormat)) {
        return STATUS_INVALID_PARAMETER;
    }
    formatSet_ = true;
    return STATUS_SUCCESS;
}

NTSTATUS PawWaveRtStream::SetState(KSSTATE State) {
    switch (State) {
        case KSSTATE_STOP:
            StopWorker();
            state_ = KSSTATE_STOP;
            packetIndex_ = 0;
            InterlockedExchange64(&bytesProduced_, 0);
            return STATUS_SUCCESS;

        case KSSTATE_ACQUIRE:
        case KSSTATE_PAUSE:
            StopWorker();
            state_ = State;
            return STATUS_SUCCESS;

        case KSSTATE_RUN:
            if (!formatSet_ || bufferVa_ == nullptr || bufferMdl_ == nullptr ||
                packetBytes_ == 0 || notificationCount_ == 0) {
                return STATUS_UNSUCCESSFUL;
            }
            if (state_ == KSSTATE_RUN) {
                return STATUS_SUCCESS;
            }
            state_ = KSSTATE_RUN;
            packetIndex_ = 0;
            InterlockedExchange64(&bytesProduced_, 0);
            if (!StartWorker()) {
                state_ = KSSTATE_STOP;
                return STATUS_INSUFFICIENT_RESOURCES;
            }
            return STATUS_SUCCESS;

        default:
            return STATUS_INVALID_PARAMETER;
    }
}

bool PawWaveRtStream::StartWorker() {
    if (threadObject_ != nullptr) {
        return true;
    }
    InterlockedExchange(&stopRequested_, 0);
    KeResetEvent(&stopEvent_);
    HANDLE handle = nullptr;
    // OBJ_KERNEL_HANDLE keeps the thread handle out of any user process handle
    // table even if SetState(KSSTATE_RUN) runs in a user-mode process context.
    OBJECT_ATTRIBUTES threadAttributes;
    InitializeObjectAttributes(&threadAttributes, nullptr, OBJ_KERNEL_HANDLE, nullptr, nullptr);
    NTSTATUS status = PsCreateSystemThread(&handle, THREAD_ALL_ACCESS, &threadAttributes, nullptr,
                                           nullptr, &PawWaveRtStream::StreamThreadProc, this);
    if (!NT_SUCCESS(status) || handle == nullptr) {
        return false;
    }
    // KeWaitForSingleObject needs the dispatcher object, not the HANDLE.
    // TODO(WDK): confirm ObReferenceObjectByHandle + *PsThreadType usage.
    PETHREAD threadObject = nullptr;
    status = ObReferenceObjectByHandle(handle, SYNCHRONIZE, *PsThreadType, KernelMode,
                                       reinterpret_cast<PVOID*>(&threadObject), nullptr);
    if (!NT_SUCCESS(status) || threadObject == nullptr) {
        // The thread is already running against `this`: stop it and wait for
        // exit before closing the handle, so it cannot touch freed state.
        InterlockedExchange(&stopRequested_, 1);
        KeSetEvent(&stopEvent_, IO_NO_INCREMENT, FALSE);
        // TODO(WDK): confirm ZwWaitForSingleObject availability/usage here.
        ZwWaitForSingleObject(handle, FALSE, nullptr);
        ZwClose(handle);
        return false;
    }
    ZwClose(handle);
    threadObject_ = threadObject;
    return true;
}

void PawWaveRtStream::StopWorker() {
    if (threadObject_ == nullptr) {
        return;
    }
    InterlockedExchange(&stopRequested_, 1);
    KeSetEvent(&stopEvent_, IO_NO_INCREMENT, FALSE);
    KeWaitForSingleObject(threadObject_, Executive, KernelMode, FALSE, nullptr);
    ObDereferenceObject(threadObject_);
    threadObject_ = nullptr;
}

VOID PawWaveRtStream::StreamThreadProc(PVOID context) {
    auto* self = static_cast<PawWaveRtStream*>(context);
    if (self != nullptr) {
        self->WorkerLoop();
    }
    PsTerminateSystemThread(STATUS_SUCCESS);
}

void PawWaveRtStream::WorkerLoop() {
    // Software capture pacing: one notification packet per packet period.
    // TODO(WDK): validate packet pacing/notification semantics against the
    // WaveRT capture model (and consider GetReadPacket on Windows 10+).
    const ULONG packetFrames = packetBytes_ / bytesPerFrame_;
    ULONG packetMs = (packetFrames * 1000u + paw_audio::kSampleRate - 1u) / paw_audio::kSampleRate;
    if (packetMs == 0) {
        packetMs = 1;
    }
    // Keep the wait period bounded (the 1 MiB buffer cap is ~10.9 s per packet).
    if (packetMs > 11000) {
        packetMs = 11000;
    }
    LARGE_INTEGER timeout;
    timeout.QuadPart = -10000LL * static_cast<LONGLONG>(packetMs);

    while (InterlockedCompareExchange(&stopRequested_, 0, 0) == 0) {
        const NTSTATUS waitStatus =
            KeWaitForSingleObject(&stopEvent_, Executive, KernelMode, FALSE, &timeout);
        if (waitStatus != STATUS_TIMEOUT) {
            break;  // stop was requested
        }
        if (InterlockedCompareExchange(&stopRequested_, 0, 0) != 0) {
            break;
        }
        // Runs at PASSIVE_LEVEL on a system thread: Zw file/section calls in
        // PawPcmSource are permitted here.
        FillPacket();
    }
}

void PawWaveRtStream::FillPacket() {
    if (bufferVa_ == nullptr || pcm_ == nullptr || packetBytes_ == 0 ||
        notificationCount_ == 0) {
        return;
    }
    if (packetIndex_ >= notificationCount_) {
        packetIndex_ = 0;
    }
    const ULONG offset = packetIndex_ * packetBytes_;
    if (offset + packetBytes_ > bufferSize_) {
        packetIndex_ = 0;
        return;
    }
    const uint32_t frames = packetBytes_ / bytesPerFrame_;
    auto* dst = reinterpret_cast<int16_t*>(bufferVa_ + offset);
    pcm_->ReadFrames(dst, frames);

    ++packetIndex_;
    if (packetIndex_ >= notificationCount_) {
        packetIndex_ = 0;
    }
    InterlockedExchangeAdd64(&bytesProduced_, static_cast<LONG64>(packetBytes_));
    SignalEvents();
}

void PawWaveRtStream::SignalEvents() {
    // Spin lock keeps the event pointers valid against
    // UnregisterNotificationEvent racing with the worker thread.
    KIRQL irql;
    KeAcquireSpinLock(&lock_, &irql);
    for (size_t i = 0; i < kMaxNotificationEvents; ++i) {
        if (events_[i] != nullptr) {
            KeSetEvent(events_[i], IO_NO_INCREMENT, FALSE);
        }
    }
    KeReleaseSpinLock(&lock_, irql);
}

NTSTATUS PawWaveRtStream::GetPosition(PKSAUDIO_POSITION Position) {
    if (Position == nullptr) {
        return STATUS_INVALID_PARAMETER;
    }
    const ULONGLONG produced =
        static_cast<ULONGLONG>(InterlockedCompareExchange64(&bytesProduced_, 0, 0));
    // Snapshot the buffer size atomically: this method can run at
    // DISPATCH_LEVEL while the buffer is being freed at PASSIVE_LEVEL.
    const ULONG bufferBytes = static_cast<ULONG>(InterlockedCompareExchange(&bufferBytesAtomic_, 0, 0));
    const ULONGLONG offset = (bufferBytes != 0) ? (produced % bufferBytes) : 0;
    // TODO(WDK): verify capture semantics of KSAUDIO_POSITION (PlayOffset =
    // read position, WriteOffset = record position). Both are reported at the
    // captured position until client-read tracking is implemented.
    Position->PlayOffset = offset;
    Position->WriteOffset = offset;
    return STATUS_SUCCESS;
}

NTSTATUS PawWaveRtStream::GetClockRegister(KSRTAUDIO_HWREGISTER* Register) {
    if (Register == nullptr) {
        return STATUS_INVALID_PARAMETER;
    }
    RtlZeroMemory(Register, sizeof(*Register));
    // Virtual device: no hardware clock register. TODO(WDK): confirm the port
    // driver falls back to GetPosition when this returns STATUS_NOT_SUPPORTED.
    return STATUS_NOT_SUPPORTED;
}

NTSTATUS PawWaveRtStream::GetPositionRegister(KSRTAUDIO_HWREGISTER* Register) {
    if (Register == nullptr) {
        return STATUS_INVALID_PARAMETER;
    }
    RtlZeroMemory(Register, sizeof(*Register));
    // Virtual device: no memory-mapped position register. TODO(WDK): verify.
    return STATUS_NOT_SUPPORTED;
}

VOID PawWaveRtStream::GetHWLatency(KSRTAUDIO_HWLATENCY* hwLatency) {
    if (hwLatency != nullptr) {
        RtlZeroMemory(hwLatency, sizeof(*hwLatency));
    }
}

NTSTATUS PawWaveRtStream::AllocateBufferWithNotification(ULONG NotificationCount,
                                                         ULONG RequestedSize,
                                                         PMDL* AudioBufferMdl, ULONG* ActualSize,
                                                         ULONG* OffsetFromFirstPage,
                                                         MEMORY_CACHING_TYPE* CacheType) {
    if (AudioBufferMdl == nullptr || ActualSize == nullptr || OffsetFromFirstPage == nullptr ||
        CacheType == nullptr) {
        return STATUS_INVALID_PARAMETER;
    }
    *AudioBufferMdl = nullptr;
    *ActualSize = 0;
    *OffsetFromFirstPage = 0;
    if (RequestedSize == 0 || RequestedSize > kMaxWaveRtBufferBytes) {
        return STATUS_INVALID_PARAMETER;
    }
    if (NotificationCount != 1 && NotificationCount != 2) {
        return STATUS_INVALID_PARAMETER;
    }
    if (bufferMdl_ != nullptr) {
        return STATUS_UNSUCCESSFUL;  // already allocated
    }
    if (portStream_ == nullptr) {
        return STATUS_DEVICE_NOT_READY;
    }

    PHYSICAL_ADDRESS highAddress;
    highAddress.QuadPart = MAXLONGLONG;
    PMDL mdl = portStream_->AllocatePagesForMdl(highAddress, RequestedSize);
    if (mdl == nullptr) {
        return STATUS_INSUFFICIENT_RESOURCES;
    }
    const ULONG actualSize = MmGetMdlByteCount(mdl);
    if (actualSize < RequestedSize) {
        portStream_->FreePagesFromMdl(mdl);
        return STATUS_INSUFFICIENT_RESOURCES;
    }

    // The buffer is filled by the software capture worker, so a kernel VA is
    // required (no DMA engine exists in this virtual device).
    PVOID va = portStream_->MapAllocatedPages(mdl, MmCached);
    if (va == nullptr) {
        portStream_->FreePagesFromMdl(mdl);
        return STATUS_INSUFFICIENT_RESOURCES;
    }

    const ULONG totalFrames = actualSize / bytesPerFrame_;
    const ULONG packetFrames = totalFrames / NotificationCount;
    const ULONG packetBytes = packetFrames * bytesPerFrame_;
    if (packetFrames == 0 || packetBytes == 0 ||
        static_cast<ULONGLONG>(packetBytes) * NotificationCount >
            static_cast<ULONGLONG>(actualSize)) {
        portStream_->UnmapAllocatedPages(va, mdl);
        portStream_->FreePagesFromMdl(mdl);
        return STATUS_INVALID_PARAMETER;
    }

    bufferMdl_ = mdl;
    bufferSize_ = actualSize;
    bufferVa_ = static_cast<uint8_t*>(va);
    notificationCount_ = NotificationCount;
    packetBytes_ = packetBytes;
    packetIndex_ = 0;
    InterlockedExchange(&bufferBytesAtomic_, static_cast<LONG>(actualSize));

    *AudioBufferMdl = mdl;
    *ActualSize = actualSize;
    *OffsetFromFirstPage = 0;
    *CacheType = MmCached;
    return STATUS_SUCCESS;
}

VOID PawWaveRtStream::FreeBufferWithNotification(PMDL AudioBufferMdl, ULONG BufferSize) {
    UNREFERENCED_PARAMETER(BufferSize);
    if (AudioBufferMdl == nullptr || AudioBufferMdl != bufferMdl_) {
        return;
    }
    // Never unmap/free while the worker thread might still be writing.
    StopWorker();
    state_ = KSSTATE_STOP;
    packetIndex_ = 0;
    ReleaseBuffer();
}

NTSTATUS PawWaveRtStream::AllocateAudioBuffer(ULONG RequestedSize, PMDL* AudioBufferMdl,
                                              ULONG* ActualSize, ULONG* OffsetFromFirstPage,
                                              MEMORY_CACHING_TYPE* CacheType) {
    // Same bounded buffer; notification event registration is optional.
    return AllocateBufferWithNotification(1, RequestedSize, AudioBufferMdl, ActualSize,
                                          OffsetFromFirstPage, CacheType);
}

VOID PawWaveRtStream::FreeAudioBuffer(PMDL AudioBufferMdl, ULONG BufferSize) {
    FreeBufferWithNotification(AudioBufferMdl, BufferSize);
}

void PawWaveRtStream::ReleaseBuffer() {
    InterlockedExchange(&bufferBytesAtomic_, 0);
    if (portStream_ != nullptr && bufferMdl_ != nullptr) {
        if (bufferVa_ != nullptr) {
            portStream_->UnmapAllocatedPages(bufferVa_, bufferMdl_);
        }
        portStream_->FreePagesFromMdl(bufferMdl_);
    }
    bufferVa_ = nullptr;
    bufferMdl_ = nullptr;
    bufferSize_ = 0;
    notificationCount_ = 0;
    packetBytes_ = 0;
    packetIndex_ = 0;
}

NTSTATUS PawWaveRtStream::RegisterNotificationEvent(PKEVENT NotificationEvent) {
    if (NotificationEvent == nullptr) {
        return STATUS_INVALID_PARAMETER;
    }
    KIRQL irql;
    KeAcquireSpinLock(&lock_, &irql);
    NTSTATUS status = STATUS_UNSUCCESSFUL;
    bool alreadyRegistered = false;
    for (size_t i = 0; i < kMaxNotificationEvents; ++i) {
        if (events_[i] == NotificationEvent) {
            alreadyRegistered = true;
            break;
        }
    }
    if (alreadyRegistered) {
        status = STATUS_SUCCESS;
    } else {
        for (size_t i = 0; i < kMaxNotificationEvents; ++i) {
            if (events_[i] == nullptr) {
                events_[i] = NotificationEvent;
                status = STATUS_SUCCESS;
                break;
            }
        }
    }
    KeReleaseSpinLock(&lock_, irql);
    return status;
}

NTSTATUS PawWaveRtStream::UnregisterNotificationEvent(PKEVENT NotificationEvent) {
    if (NotificationEvent == nullptr) {
        return STATUS_INVALID_PARAMETER;
    }
    KIRQL irql;
    KeAcquireSpinLock(&lock_, &irql);
    NTSTATUS status = STATUS_INVALID_PARAMETER;
    for (size_t i = 0; i < kMaxNotificationEvents; ++i) {
        if (events_[i] == NotificationEvent) {
            events_[i] = nullptr;
            status = STATUS_SUCCESS;
            break;
        }
    }
    KeReleaseSpinLock(&lock_, irql);
    return status;
}
