// driver.cpp - PortCls/WaveRT adapter entry points for the phone-as-webcam
// virtual microphone (ROOT\phone_as_webcam_vmic).
//
// Model: classic WDM PortCls adapter + WaveRT capture miniport (see
// wave_rt_miniport.h). Startup follows the public Microsoft Learn "Startup
// Sequence" for audio adapter drivers:
//   DriverEntry -> PcInitializeAdapterDriver(..., AddDevice)
//   AddDevice   -> PcAddAdapterDevice(..., StartDevice, ...)
//   StartDevice -> miniport + PcNewPort(CLSID_PortWaveRT) +
//                  port->Init(DeviceObject, Irp, miniport, NULL, ResourceList) +
//                  PcRegisterSubdevice(DeviceObject, L"PawWaveRT", port)
// This model is WDM, not WDF/ACX, so there is no WDF EvtDeviceAdd: the
// equivalent device-creation callbacks are PawAddDevice / PawStartDevice.
//
// Compiled against the NuGet WDK 10.0.26100.0 (see build.ps1); runtime
// installation/hardware verification is tracked in VERIFICATION.md.
#define INITGUID
#include <ntifs.h>
#include <portcls.h>
#include <ks.h>
#include <ksmedia.h>

#include "paw_kernel_alloc.h"
#include "paw_pcm_source.h"
#include "topology_miniport.h"
#include "wave_rt_miniport.h"

void* __cdecl operator new(decltype(sizeof(0)), void* where) noexcept { return where; }
void __cdecl operator delete(void*, void*) noexcept {}
// MSVC emits scalar deleting destructors for polymorphic classes; PawDeleteObject
// calls the destructor + ExFreePoolWithTag explicitly, so this is intentionally
// a no-op. Never use `delete` on PawNewObject allocations.
void __cdecl operator delete(void*, decltype(sizeof(0))) noexcept {}

namespace {

// Appended to the PortCls device extension (PORT_CLASS_DEVICE_EXTENSION_SIZE).
struct PawAdapterContext {
    PawPcmSource* pcm;
};

static_assert(sizeof(PawAdapterContext) <= 64, "adapter context stays small");

// Must match the reference string used by the INF AddInterface lines
// (KSNAME_Audio / KSNAME_Capture / KSNAME_Realtime = "PawWaveRT"); verify with
// the WDK INF/PortCls docs during a real install.
WCHAR g_PawSubdeviceName[] = L"PawWaveRT";
WCHAR g_PawTopologySubdeviceName[] = L"PawTopology";

PawAdapterContext* GetAdapterContext(PDEVICE_OBJECT deviceObject) {
    return reinterpret_cast<PawAdapterContext*>(
        static_cast<PCHAR>(deviceObject->DeviceExtension) + PORT_CLASS_DEVICE_EXTENSION_SIZE);
}

// IRP_MN_START_DEVICE handler invoked by PortCls via PcAddAdapterDevice.
NTSTATUS PawStartDevice(PDEVICE_OBJECT DeviceObject, PIRP Irp, PRESOURCELIST ResourceList) {
    PawAdapterContext* context = GetAdapterContext(DeviceObject);
    // Device stop/restart is not implemented yet. If a start arrives while a
    // previous PawPcmSource still exists, fail cleanly instead of leaking or
    // overwriting a possibly-live pointer.
    if (context->pcm != nullptr) {
        return STATUS_UNSUCCESSFUL;
    }

    auto* pcm = PawNewObject<PawPcmSource>(POOL_FLAG_NON_PAGED, kPawPoolTag);
    if (pcm == nullptr) {
        return STATUS_INSUFFICIENT_RESOURCES;
    }
    context->pcm = pcm;

    auto* miniport = PawNewObject<PawWaveRtMiniport>(POOL_FLAG_NON_PAGED, kPawPoolTag);
    if (miniport == nullptr) {
        PawDeleteObject(pcm, kPawPoolTag);
        context->pcm = nullptr;
        return STATUS_INSUFFICIENT_RESOURCES;
    }
    miniport->SetPcmSource(pcm);

    auto* topology = PawNewObject<PawTopologyMiniport>(POOL_FLAG_NON_PAGED, kPawPoolTag);
    if (topology == nullptr) {
        miniport->SetPcmSource(nullptr);
        miniport->Release();
        PawDeleteObject(pcm, kPawPoolTag);
        context->pcm = nullptr;
        return STATUS_INSUFFICIENT_RESOURCES;
    }

    PPORT port = nullptr;
    NTSTATUS status = PcNewPort(&port, CLSID_PortWaveRT);
    if (!NT_SUCCESS(status) || port == nullptr) {
        topology->Release();
        miniport->SetPcmSource(nullptr);
        miniport->Release();
        PawDeleteObject(pcm, kPawPoolTag);
        context->pcm = nullptr;
        return NT_SUCCESS(status) ? STATUS_INSUFFICIENT_RESOURCES : status;
    }

    PPORT topologyPort = nullptr;
    status = PcNewPort(&topologyPort, CLSID_PortTopology);
    if (!NT_SUCCESS(status) || topologyPort == nullptr) {
        port->Release();
        topology->Release();
        miniport->SetPcmSource(nullptr);
        miniport->Release();
        PawDeleteObject(pcm, kPawPoolTag);
        context->pcm = nullptr;
        return NT_SUCCESS(status) ? STATUS_INSUFFICIENT_RESOURCES : status;
    }

    // IPort::Init binds each port to its miniport.
    status = port->Init(DeviceObject, Irp, miniport, nullptr, ResourceList);
    if (!NT_SUCCESS(status)) {
        topologyPort->Release();
        port->Release();
        topology->Release();
        miniport->SetPcmSource(nullptr);
        miniport->Release();
        PawDeleteObject(pcm, kPawPoolTag);
        context->pcm = nullptr;
        return status;
    }

    status = topologyPort->Init(DeviceObject, Irp, topology, nullptr, ResourceList);
    if (!NT_SUCCESS(status)) {
        topologyPort->Release();
        port->Release();
        topology->Release();
        miniport->SetPcmSource(nullptr);
        miniport->Release();
        PawDeleteObject(pcm, kPawPoolTag);
        context->pcm = nullptr;
        return status;
    }

    status = PcRegisterSubdevice(DeviceObject, g_PawSubdeviceName, port);
    if (!NT_SUCCESS(status)) {
        topologyPort->Release();
        port->Release();
        topology->Release();
        miniport->SetPcmSource(nullptr);
        miniport->Release();
        PawDeleteObject(pcm, kPawPoolTag);
        context->pcm = nullptr;
        return status;
    }

    status = PcRegisterSubdevice(DeviceObject, g_PawTopologySubdeviceName, topologyPort);
    if (!NT_SUCCESS(status)) {
        topologyPort->Release();
        port->Release();
        topology->Release();
        miniport->SetPcmSource(nullptr);
        miniport->Release();
        PawDeleteObject(pcm, kPawPoolTag);
        context->pcm = nullptr;
        return status;
    }

    // Hardwire the topology filter's output pin to the WaveRT bridge input pin.
    status = PcRegisterPhysicalConnection(DeviceObject,
                                          static_cast<PUNKNOWN>(topologyPort),
                                          kPawTopologyWavePinId,
                                          static_cast<PUNKNOWN>(port),
                                          kPawWaveBridgePinId);
    if (!NT_SUCCESS(status)) {
        topologyPort->Release();
        port->Release();
        topology->Release();
        miniport->SetPcmSource(nullptr);
        miniport->Release();
        PawDeleteObject(pcm, kPawPoolTag);
        context->pcm = nullptr;
        return status;
    }

    topologyPort->Release();
    port->Release();
    topology->Release();
    miniport->Release();
    return STATUS_SUCCESS;
}

// IRP_MN_ADD_DEVICE callback installed by PcInitializeAdapterDriver.
NTSTATUS PawAddDevice(PDRIVER_OBJECT DriverObject, PDEVICE_OBJECT PhysicalDeviceObject) {
    // Signature verified against portcls.h (DriverObject, PhysicalDeviceObject,
    // StartDevice, MaxObjects, DeviceExtensionSize).
    return PcAddAdapterDevice(DriverObject, PhysicalDeviceObject, PawStartDevice, kPawMaxMiniports,
                              PORT_CLASS_DEVICE_EXTENSION_SIZE + sizeof(PawAdapterContext));
}

}  // namespace

extern "C" NTSTATUS DriverEntry(PDRIVER_OBJECT DriverObject, PUNICODE_STRING RegistryPath) {
    // PortCls installs the IRP and AddDevice handlers on DriverObject.
    return PcInitializeAdapterDriver(DriverObject, RegistryPath, PawAddDevice);
}
