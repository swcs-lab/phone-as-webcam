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
// WDK VERIFICATION REQUIRED: this file has not been compiled (no WDK on this
// machine). Signature checks and TODOs are detailed in wave_rt_miniport.h.
#include <ntddk.h>
#include <portcls.h>
#include <ks.h>
#include <ksmedia.h>

#include "paw_kernel_alloc.h"
#include "paw_pcm_source.h"
#include "wave_rt_miniport.h"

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

PawAdapterContext* GetAdapterContext(PDEVICE_OBJECT deviceObject) {
    return reinterpret_cast<PawAdapterContext*>(
        static_cast<PCHAR>(deviceObject->DeviceExtension) + PORT_CLASS_DEVICE_EXTENSION_SIZE);
}

// IRP_MN_START_DEVICE handler invoked by PortCls via PcAddAdapterDevice.
NTSTATUS PawStartDevice(PDEVICE_OBJECT DeviceObject, PIRP Irp, PRESOURCELIST ResourceList) {
    PawAdapterContext* context = GetAdapterContext(DeviceObject);
    // TODO(WDK): device stop/restart is not implemented in this scaffold. If a
    // start arrives while a previous PawPcmSource still exists, fail cleanly
    // instead of leaking or overwriting a possibly-live pointer.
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

    PPORT port = nullptr;
    NTSTATUS status = PcNewPort(&port, CLSID_PortWaveRT);
    if (!NT_SUCCESS(status) || port == nullptr) {
        miniport->Release();
        PawDeleteObject(pcm, kPawPoolTag);
        context->pcm = nullptr;
        return NT_SUCCESS(status) ? STATUS_INSUFFICIENT_RESOURCES : status;
    }

    // IPort::Init binds the WaveRT port to our miniport (calls
    // IMiniportWaveRT::Init). UnknownAdapter is optional and NULL here.
    // TODO(WDK): confirm reference ownership of miniport/port around Init and
    // PcRegisterSubdevice (the port driver retains its own references).
    status = port->Init(DeviceObject, Irp, miniport, nullptr, ResourceList);
    if (!NT_SUCCESS(status)) {
        // Clear the back-pointer before releasing references that may free the
        // miniport (never touch miniport after its final Release()).
        miniport->SetPcmSource(nullptr);
        port->Release();
        miniport->Release();
        PawDeleteObject(pcm, kPawPoolTag);
        context->pcm = nullptr;
        return status;
    }

    status = PcRegisterSubdevice(DeviceObject, g_PawSubdeviceName, port);
    if (!NT_SUCCESS(status)) {
        // TODO(WDK): if registration fails after Init, the port may still hold
        // a reference to the miniport; validate cleanup on failure. Clear the
        // pcm back-pointer before any Release() that could free the miniport.
        miniport->SetPcmSource(nullptr);
        port->Release();
        miniport->Release();
        PawDeleteObject(pcm, kPawPoolTag);
        context->pcm = nullptr;
        return status;
    }
    port->Release();
    miniport->Release();
    return STATUS_SUCCESS;
}

// IRP_MN_ADD_DEVICE callback installed by PcInitializeAdapterDriver.
NTSTATUS PawAddDevice(PDRIVER_OBJECT DriverObject, PDEVICE_OBJECT PhysicalDeviceObject) {
    // TODO(WDK): confirm the PcAddAdapterDevice signature
    // (DriverObject, PhysicalDeviceObject, StartDevice, MaxObjects,
    // DeviceExtensionSize) against the installed portcls.h.
    return PcAddAdapterDevice(DriverObject, PhysicalDeviceObject, PawStartDevice, kPawMaxMiniports,
                              PORT_CLASS_DEVICE_EXTENSION_SIZE + sizeof(PawAdapterContext));
}

}  // namespace

extern "C" NTSTATUS DriverEntry(PDRIVER_OBJECT DriverObject, PUNICODE_STRING RegistryPath) {
    // PortCls installs the IRP and AddDevice handlers on DriverObject.
    return PcInitializeAdapterDriver(DriverObject, RegistryPath, PawAddDevice);
}
