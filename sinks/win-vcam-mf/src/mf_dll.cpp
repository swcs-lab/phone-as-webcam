// COM DLL entry points for the phone-as-webcam Media Foundation virtual camera
// media source. Registration (HKLM COM class + virtual camera entry) is done
// by phone-as-webcam-vcam-mf.exe (elevated for the COM class).
#include <atomic>
#include <new>

#include <windows.h>
#include <mfapi.h>

#include "mf_activate.h"
#include "mf_ids.h"
#include "mf_module.h"

namespace vcam_mf {
namespace {
std::atomic<LONG> g_cObjects{0};
std::atomic<LONG> g_cServerLocks{0};
HINSTANCE g_hModule = nullptr;
}  // namespace

void ModuleObjectCreated() {
    g_cObjects.fetch_add(1, std::memory_order_relaxed);
}

void ModuleObjectDestroyed() {
    g_cObjects.fetch_sub(1, std::memory_order_relaxed);
}

void ModuleLockServer(bool lock) {
    if (lock) {
        g_cServerLocks.fetch_add(1, std::memory_order_relaxed);
    } else {
        g_cServerLocks.fetch_sub(1, std::memory_order_relaxed);
    }
}

bool ModuleCanUnload() {
    return g_cObjects.load(std::memory_order_acquire) == 0 &&
           g_cServerLocks.load(std::memory_order_acquire) == 0;
}

}  // namespace vcam_mf

extern "C" BOOL WINAPI DllMain(HINSTANCE instance, DWORD reason, LPVOID reserved) {
    (void)reserved;
    if (reason == DLL_PROCESS_ATTACH) {
        vcam_mf::g_hModule = instance;
        DisableThreadLibraryCalls(instance);
    }
    return TRUE;
}

extern "C" HRESULT STDAPICALLTYPE DllCanUnloadNow() {
    return vcam_mf::ModuleCanUnload() ? S_OK : S_FALSE;
}

extern "C" HRESULT STDAPICALLTYPE DllGetClassObject(REFCLSID rclsid, REFIID riid, LPVOID* ppv) {
    if (ppv == nullptr) {
        return E_POINTER;
    }
    *ppv = nullptr;
    if (!IsEqualCLSID(rclsid, vcam_mf::kClsidSource)) {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    if (!IsEqualIID(riid, IID_IClassFactory) && !IsEqualIID(riid, IID_IUnknown)) {
        return E_NOINTERFACE;
    }
    auto* factory = new (std::nothrow) vcam_mf::MfVcamClassFactory();
    if (factory == nullptr) {
        return E_OUTOFMEMORY;
    }
    const HRESULT hr = factory->QueryInterface(riid, ppv);
    factory->Release();
    return hr;
}
