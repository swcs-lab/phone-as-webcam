// topology_miniport.h - minimal PortCls topology filter for the
// phone-as-webcam virtual microphone.
//
// The topology filter exposes one physical microphone bridge pin
// (KSNODETYPE_MICROPHONE) connected to the WaveRT capture filter's bridge pin
// via PcRegisterPhysicalConnection. Windows AudioEndpointBuilder uses that
// unconnected microphone bridge pin to create the capture endpoint.
#pragma once

#include <ntifs.h>
#include <portcls.h>
#include <ks.h>
#include <ksmedia.h>

// Topology filter pin IDs: 0 = microphone bridge, 1 = wave filter bridge.
constexpr ULONG kPawTopologyMicPinId = 0;
constexpr ULONG kPawTopologyWavePinId = 1;

class PawTopologyMiniport final : public IMiniportTopology {
public:
    PawTopologyMiniport();
    // COM interfaces have no virtual destructor; destroyed explicitly by
    // PawDeleteObject() from Release().
    ~PawTopologyMiniport();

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

    // IMiniportTopology
    NTSTATUS Init(PUNKNOWN UnknownAdapter, PRESOURCELIST ResourceList,
                  PPORTTOPOLOGY Port) override;

private:
    LONG refCount_ = 1;
    bool initialised_ = false;
};
