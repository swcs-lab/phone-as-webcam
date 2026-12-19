// COM DLL entry points and per-user (HKCU) registration for the
// phone-as-webcam Virtual Camera DirectShow source filter.
#include <cwchar>
#include <new>
#include <string>

#include <windows.h>
#include <dshow.h>

#include "vcam_filter.h"
#include "vcam_guids.h"

namespace vcam {
std::atomic<LONG> g_cObjects{0};
HINSTANCE g_hModule = nullptr;
}  // namespace vcam

namespace {

constexpr wchar_t kClsidPath[] = L"Software\\Classes\\CLSID\\";

std::wstring ClsidKey(const wchar_t* clsid) {
    return std::wstring(kClsidPath) + clsid;
}

std::wstring GetModulePath() {
    std::wstring buffer(32768, L'\0');
    const DWORD length = GetModuleFileNameW(vcam::g_hModule, buffer.data(), static_cast<DWORD>(buffer.size()));
    if (length == 0 || length >= buffer.size()) {
        return std::wstring();
    }
    buffer.resize(length);
    return buffer;
}

LONG WriteStringValue(const std::wstring& subKey, const wchar_t* valueName, const wchar_t* data) {
    HKEY key = nullptr;
    LONG rc = RegCreateKeyExW(HKEY_CURRENT_USER, subKey.c_str(), 0, nullptr, REG_OPTION_NON_VOLATILE,
                              KEY_WRITE | KEY_SET_VALUE, nullptr, &key, nullptr);
    if (rc != ERROR_SUCCESS) {
        return rc;
    }
    rc = RegSetValueExW(key, valueName, 0, REG_SZ, reinterpret_cast<const BYTE*>(data),
                        static_cast<DWORD>((std::wcslen(data) + 1) * sizeof(wchar_t)));
    RegCloseKey(key);
    return rc;
}

LONG DeleteTree(const std::wstring& subKey) {
    const LONG rc = RegDeleteTreeW(HKEY_CURRENT_USER, subKey.c_str());
    if (rc == ERROR_FILE_NOT_FOUND || rc == ERROR_PATH_NOT_FOUND) {
        return ERROR_SUCCESS;
    }
    return rc;
}

}  // namespace

extern "C" BOOL WINAPI DllMain(HINSTANCE instance, DWORD reason, LPVOID reserved) {
    (void)reserved;
    if (reason == DLL_PROCESS_ATTACH) {
        vcam::g_hModule = instance;
        DisableThreadLibraryCalls(instance);
    }
    return TRUE;
}

extern "C" HRESULT STDAPICALLTYPE DllCanUnloadNow() {
    return vcam::g_cObjects.load(std::memory_order_acquire) == 0 ? S_OK : S_FALSE;
}

extern "C" HRESULT STDAPICALLTYPE DllGetClassObject(REFCLSID rclsid, REFIID riid, LPVOID* ppv) {
    if (ppv == nullptr) {
        return E_POINTER;
    }
    *ppv = nullptr;
    if (!IsEqualCLSID(rclsid, vcam::kClsidVcamFilter)) {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    if (!IsEqualIID(riid, __uuidof(IClassFactory)) && !IsEqualIID(riid, __uuidof(IUnknown))) {
        return E_NOINTERFACE;
    }
    auto* factory = new (std::nothrow) vcam::VcamClassFactory();
    if (factory == nullptr) {
        return E_OUTOFMEMORY;
    }
    const HRESULT hr = factory->QueryInterface(riid, ppv);
    factory->Release();
    return hr;
}

// Registers the filter classes and VideoInputDeviceCategory instance under
// HKEY_CURRENT_USER\Software\Classes only. No administrator rights required.
extern "C" HRESULT STDAPICALLTYPE DllRegisterServer() {
    const std::wstring modulePath = GetModulePath();
    if (modulePath.empty()) {
        return E_FAIL;
    }
    const std::wstring filterKey = ClsidKey(vcam::kFilterClsidString);
    const std::wstring inprocKey = filterKey + L"\\InprocServer32";
    const std::wstring instanceKey =
        ClsidKey(vcam::kCategoryClsidString) + L"\\Instance\\" + vcam::kFilterClsidString;

    LONG rc = WriteStringValue(filterKey, nullptr, vcam::kFriendlyName);
    if (rc == ERROR_SUCCESS) {
        rc = WriteStringValue(inprocKey, nullptr, modulePath.c_str());
    }
    if (rc == ERROR_SUCCESS) {
        rc = WriteStringValue(inprocKey, L"ThreadingModel", L"Both");
    }
    if (rc == ERROR_SUCCESS) {
        rc = WriteStringValue(instanceKey, nullptr, vcam::kFriendlyName);
    }
    if (rc == ERROR_SUCCESS) {
        rc = WriteStringValue(instanceKey, L"FriendlyName", vcam::kFriendlyName);
    }
    if (rc == ERROR_SUCCESS) {
        rc = WriteStringValue(instanceKey, L"CLSID", vcam::kFilterClsidString);
    }
    if (rc != ERROR_SUCCESS) {
        // Roll back a partial per-user registration so a failed register does
        // not leave half-written keys behind.
        (void)DeleteTree(instanceKey);
        (void)DeleteTree(filterKey);
        return HRESULT_FROM_WIN32(rc);
    }
    return S_OK;
}

// Removes only the keys created by DllRegisterServer.
extern "C" HRESULT STDAPICALLTYPE DllUnregisterServer() {
    const std::wstring filterKey = ClsidKey(vcam::kFilterClsidString);
    const std::wstring instanceKey =
        ClsidKey(vcam::kCategoryClsidString) + L"\\Instance\\" + vcam::kFilterClsidString;

    const LONG rcInstance = DeleteTree(instanceKey);
    const LONG rcFilter = DeleteTree(filterKey);
    if (rcInstance != ERROR_SUCCESS) {
        return HRESULT_FROM_WIN32(rcInstance);
    }
    if (rcFilter != ERROR_SUCCESS) {
        return HRESULT_FROM_WIN32(rcFilter);
    }
    return S_OK;
}
