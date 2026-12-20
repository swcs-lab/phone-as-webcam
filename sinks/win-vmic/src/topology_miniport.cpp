#include "topology_miniport.h"

#include "paw_kernel_alloc.h"
#include "wave_rt_miniport.h"

namespace {

KSDATARANGE g_PawTopologyBridgeRange = {
    {sizeof(KSDATARANGE), 0, 0, 0,
     {STATICGUIDOF(KSDATAFORMAT_TYPE_AUDIO)},
     {STATICGUIDOF(KSDATAFORMAT_SUBTYPE_ANALOG)},
     {STATICGUIDOF(KSDATAFORMAT_SPECIFIER_NONE)}}
};

PKSDATARANGE g_PawTopologyBridgeRanges[] = {
    &g_PawTopologyBridgeRange
};

PCPIN_DESCRIPTOR g_PawTopologyPins[] = {
    {
        // Physical microphone bridge pin: creates the capture endpoint.
        0, 0, 0, nullptr,
        {
            0, nullptr,
            0, nullptr,
            RTL_NUMBER_OF(g_PawTopologyBridgeRanges), g_PawTopologyBridgeRanges,
            KSPIN_DATAFLOW_IN,
            KSPIN_COMMUNICATION_NONE,
            &KSNODETYPE_MICROPHONE,
            nullptr,
            {0}
        }
    },
    {
        // Output side physically connected to the WaveRT bridge pin.
        0, 0, 0, nullptr,
        {
            0, nullptr,
            0, nullptr,
            RTL_NUMBER_OF(g_PawTopologyBridgeRanges), g_PawTopologyBridgeRanges,
            KSPIN_DATAFLOW_OUT,
            KSPIN_COMMUNICATION_NONE,
            &KSCATEGORY_AUDIO,
            nullptr,
            {0}
        }
    }
};

PCCONNECTION_DESCRIPTOR g_PawTopologyConnections[] = {
    {PCFILTER_NODE, kPawTopologyMicPinId, PCFILTER_NODE, kPawTopologyWavePinId}
};

const GUID g_PawTopologyCategories[] = {
    STATICGUIDOF(KSCATEGORY_AUDIO),
    STATICGUIDOF(KSCATEGORY_TOPOLOGY)
};

PCFILTER_DESCRIPTOR g_PawTopologyFilterDescriptor = {
    0,
    nullptr,
    sizeof(PCPIN_DESCRIPTOR), RTL_NUMBER_OF(g_PawTopologyPins), g_PawTopologyPins,
    sizeof(PCNODE_DESCRIPTOR), 0, nullptr,
    RTL_NUMBER_OF(g_PawTopologyConnections), g_PawTopologyConnections,
    RTL_NUMBER_OF(g_PawTopologyCategories), g_PawTopologyCategories
};

}  // namespace

PawTopologyMiniport::PawTopologyMiniport() = default;

PawTopologyMiniport::~PawTopologyMiniport() = default;

STDMETHODIMP_(ULONG) PawTopologyMiniport::AddRef() {
    return static_cast<ULONG>(InterlockedIncrement(&refCount_));
}

STDMETHODIMP_(ULONG) PawTopologyMiniport::Release() {
    const LONG count = InterlockedDecrement(&refCount_);
    if (count <= 0) {
        PawDeleteObject(this, kPawPoolTag);
        return 0;
    }
    return static_cast<ULONG>(count);
}

STDMETHODIMP PawTopologyMiniport::QueryInterface(REFIID riid, PVOID* ppv) {
    if (ppv == nullptr) {
        return STATUS_INVALID_PARAMETER;
    }
    *ppv = nullptr;
    if (IsEqualGUID(riid, IID_IUnknown) || IsEqualGUID(riid, IID_IMiniport) ||
        IsEqualGUID(riid, IID_IMiniportTopology)) {
        *ppv = static_cast<IMiniportTopology*>(this);
        AddRef();
        return STATUS_SUCCESS;
    }
    return STATUS_NOINTERFACE;
}

NTSTATUS PawTopologyMiniport::GetDescription(PPCFILTER_DESCRIPTOR* Description) {
    if (Description == nullptr) {
        return STATUS_INVALID_PARAMETER;
    }
    *Description = &g_PawTopologyFilterDescriptor;
    return STATUS_SUCCESS;
}

NTSTATUS PawTopologyMiniport::DataRangeIntersection(ULONG PinId, PKSDATARANGE DataRange,
                                                    PKSDATARANGE MatchingDataRange,
                                                    ULONG OutputBufferLength, PVOID ResultantFormat,
                                                    PULONG ResultantFormatLength) {
    UNREFERENCED_PARAMETER(PinId);
    UNREFERENCED_PARAMETER(DataRange);
    UNREFERENCED_PARAMETER(MatchingDataRange);
    UNREFERENCED_PARAMETER(OutputBufferLength);
    UNREFERENCED_PARAMETER(ResultantFormat);
    UNREFERENCED_PARAMETER(ResultantFormatLength);
    // Topology bridge pins are analog/hardwired and not instantiated; defer to
    // the port driver's default handler.
    return STATUS_NOT_IMPLEMENTED;
}

NTSTATUS PawTopologyMiniport::Init(PUNKNOWN UnknownAdapter, PRESOURCELIST ResourceList,
                                   PPORTTOPOLOGY Port) {
    UNREFERENCED_PARAMETER(UnknownAdapter);
    if (ResourceList == nullptr || Port == nullptr) {
        return STATUS_INVALID_PARAMETER;
    }
    initialised_ = true;
    return STATUS_SUCCESS;
}
