// Registration / inspection CLI for the phone-as-webcam Windows 11 Media
// Foundation virtual camera.
//
//   register-com [dll-path]   elevated: register media source COM class (HKLM)
//   unregister-com            elevated: remove HKLM COM class registration
//   register-camera           per-user: create + start virtual camera entry
//   unregister-camera         per-user: stop + remove virtual camera entry
//   status                    inspect COM/virtual-camera/device state
#include <windows.h>
#include <mfapi.h>
#include <mferror.h>
#include <mfidl.h>
#include <mfobjects.h>
#include <mfvirtualcamera.h>

#include <cstdarg>
#include <cstdio>
#include <string>
#include <vector>

#include "mf_ids.h"

namespace {

void Print(const wchar_t* format, ...) {
    wchar_t buffer[2048] = {};
    va_list args;
    va_start(args, format);
    _vsnwprintf_s(buffer, _countof(buffer), _TRUNCATE, format, args);
    va_end(args);
    const int needed = WideCharToMultiByte(CP_UTF8, 0, buffer, -1, nullptr, 0, nullptr, nullptr);
    if (needed > 0) {
        std::string utf8(static_cast<size_t>(needed - 1), '\0');
        WideCharToMultiByte(CP_UTF8, 0, buffer, -1, utf8.data(), needed, nullptr, nullptr);
        std::fputs(utf8.c_str(), stdout);
        std::fputc('\n', stdout);
        std::fflush(stdout);
    }
}

std::wstring ModuleDir() {
    std::wstring path(32768, L'\0');
    const DWORD length = GetModuleFileNameW(nullptr, path.data(), static_cast<DWORD>(path.size()));
    path.resize(length);
    const size_t slash = path.find_last_of(L"\\/");
    return slash == std::wstring::npos ? std::wstring() : path.substr(0, slash);
}

bool FileExists(const std::wstring& path) {
    const DWORD attrs = GetFileAttributesW(path.c_str());
    return attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_DIRECTORY) == 0;
}

std::wstring ClsidRegistryKey() {
    return std::wstring(L"Software\\Classes\\CLSID\\") + vcam_mf::kSourceClsidString;
}

LONG SetRegString(HKEY root, const std::wstring& subkey, const wchar_t* name, const std::wstring& value) {
    HKEY key = nullptr;
    LONG rc = RegCreateKeyExW(root, subkey.c_str(), 0, nullptr, REG_OPTION_NON_VOLATILE, KEY_WRITE | KEY_SET_VALUE,
                              nullptr, &key, nullptr);
    if (rc != ERROR_SUCCESS) {
        return rc;
    }
    rc = RegSetValueExW(key, name, 0, REG_SZ, reinterpret_cast<const BYTE*>(value.c_str()),
                        static_cast<DWORD>((value.size() + 1) * sizeof(wchar_t)));
    RegCloseKey(key);
    return rc;
}

bool ReadRegString(HKEY root, const std::wstring& subkey, const wchar_t* name, std::wstring* out) {
    HKEY key = nullptr;
    if (RegOpenKeyExW(root, subkey.c_str(), 0, KEY_READ, &key) != ERROR_SUCCESS) {
        return false;
    }
    DWORD type = 0;
    DWORD size = 0;
    LONG rc = RegQueryValueExW(key, name, nullptr, &type, nullptr, &size);
    if (rc != ERROR_SUCCESS || type != REG_SZ || size == 0) {
        RegCloseKey(key);
        return false;
    }
    std::wstring value(size / sizeof(wchar_t), L'\0');
    rc = RegQueryValueExW(key, name, nullptr, &type, reinterpret_cast<BYTE*>(value.data()), &size);
    RegCloseKey(key);
    if (rc != ERROR_SUCCESS) {
        return false;
    }
    while (!value.empty() && value.back() == L'\0') {
        value.pop_back();
    }
    *out = value;
    return true;
}

int RegisterCom(const std::wstring& dllPath) {
    if (!vcam_mf::IsElevatedProcess()) {
        Print(L"register-com requires an elevated (Administrator) process.");
        return 1;
    }
    if (!FileExists(dllPath)) {
        Print(L"media source DLL not found: %s", dllPath.c_str());
        return 1;
    }
    const std::wstring clsidKey = ClsidRegistryKey();
    const std::wstring inprocKey = clsidKey + L"\\InprocServer32";
    LONG rc = SetRegString(HKEY_LOCAL_MACHINE, clsidKey, nullptr, vcam_mf::kSourceDisplayName);
    if (rc == ERROR_SUCCESS) {
        rc = SetRegString(HKEY_LOCAL_MACHINE, inprocKey, nullptr, dllPath);
    }
    if (rc == ERROR_SUCCESS) {
        rc = SetRegString(HKEY_LOCAL_MACHINE, inprocKey, L"ThreadingModel", L"Both");
    }
    if (rc != ERROR_SUCCESS) {
        (void)RegDeleteTreeW(HKEY_LOCAL_MACHINE, clsidKey.c_str());
        Print(L"failed to write HKLM COM registration (error %ld). Run from an elevated PowerShell.", rc);
        return 1;
    }
    Print(L"Registered media source COM class:");
    Print(L"  CLSID:        %s", vcam_mf::kSourceClsidString);
    Print(L"  InprocServer: %s", dllPath.c_str());
    return 0;
}

int UnregisterCom() {
    if (!vcam_mf::IsElevatedProcess()) {
        Print(L"unregister-com requires an elevated (Administrator) process.");
        return 1;
    }
    const std::wstring clsidKey = ClsidRegistryKey();
    const LONG rc = RegDeleteTreeW(HKEY_LOCAL_MACHINE, clsidKey.c_str());
    if (rc != ERROR_SUCCESS && rc != ERROR_FILE_NOT_FOUND && rc != ERROR_PATH_NOT_FOUND) {
        Print(L"failed to remove HKLM COM registration (error %ld).", rc);
        return 1;
    }
    Print(L"Unregistered media source COM class %s", vcam_mf::kSourceClsidString);
    return 0;
}

int RegisterCamera() {
    const HRESULT co = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    (void)co;
    HRESULT hr = MFStartup(MF_VERSION);
    if (FAILED(hr)) {
        Print(L"MFStartup failed: 0x%08X", static_cast<unsigned>(hr));
        CoUninitialize();
        return 1;
    }
    IMFVirtualCamera* camera = nullptr;
    hr = MFCreateVirtualCamera(MFVirtualCameraType_SoftwareCameraSource, MFVirtualCameraLifetime_System,
                               MFVirtualCameraAccess_CurrentUser, vcam_mf::kVirtualCameraName,
                               vcam_mf::kSourceClsidString, nullptr, 0, &camera);
    if (FAILED(hr)) {
        Print(L"MFCreateVirtualCamera failed: 0x%08X", static_cast<unsigned>(hr));
        MFShutdown();
        CoUninitialize();
        return 1;
    }
    hr = camera->Start(nullptr);
    if (FAILED(hr)) {
        Print(L"IMFVirtualCamera::Start failed: 0x%08X", static_cast<unsigned>(hr));
        if (hr == REGDB_E_CLASSNOTREG) {
            Print(L"hint: register the media source COM class first (run register.ps1 elevated): register-com");
        } else if (hr == E_ACCESSDENIED) {
            Print(L"hint: camera privacy settings deny access for this user/app");
        }
        camera->Release();
        MFShutdown();
        CoUninitialize();
        return 1;
    }
    Print(L"Virtual camera started (system lifetime, current user):");
    Print(L"  friendlyName: %s  (shown by Windows as \"phone-as-webcam (Windows Virtual Camera)\")",
          vcam_mf::kVirtualCameraName);
    Print(L"  sourceId:     %s", vcam_mf::kSourceClsidString);
    camera->Release();
    MFShutdown();
    CoUninitialize();
    return 0;
}

int UnregisterCamera() {
    const HRESULT co = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    (void)co;
    HRESULT hr = MFStartup(MF_VERSION);
    if (FAILED(hr)) {
        Print(L"MFStartup failed: 0x%08X", static_cast<unsigned>(hr));
        CoUninitialize();
        return 1;
    }
    IMFVirtualCamera* camera = nullptr;
    hr = MFCreateVirtualCamera(MFVirtualCameraType_SoftwareCameraSource, MFVirtualCameraLifetime_System,
                               MFVirtualCameraAccess_CurrentUser, vcam_mf::kVirtualCameraName,
                               vcam_mf::kSourceClsidString, nullptr, 0, &camera);
    if (FAILED(hr)) {
        Print(L"MFCreateVirtualCamera failed: 0x%08X", static_cast<unsigned>(hr));
        MFShutdown();
        CoUninitialize();
        return 1;
    }
    hr = camera->Remove();
    camera->Release();
    MFShutdown();
    CoUninitialize();
    if (FAILED(hr) && hr != HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND) && hr != HRESULT_FROM_WIN32(ERROR_NOT_FOUND)) {
        Print(L"IMFVirtualCamera::Remove failed: 0x%08X", static_cast<unsigned>(hr));
        return 1;
    }
    Print(L"Virtual camera removed (or was not registered): %s", vcam_mf::kVirtualCameraName);
    return 0;
}

int Status() {
    const std::wstring clsidKey = ClsidRegistryKey();
    std::wstring dllPath;
    const bool comRegistered = ReadRegString(HKEY_LOCAL_MACHINE, clsidKey + L"\\InprocServer32", nullptr, &dllPath);
    Print(L"COM registration (HKLM): %s", comRegistered ? L"present" : L"missing");
    if (comRegistered) {
        Print(L"  InprocServer32: %s (%s)", dllPath.c_str(), FileExists(dllPath) ? L"exists" : L"MISSING FILE");
    }
    const std::wstring ipcDir = vcam_mf::CrossShmDir();
    const DWORD ipcAttrs = GetFileAttributesW(ipcDir.c_str());
    Print(L"Cross-session SHM dir: %s (%s)", ipcDir.c_str(),
          ipcAttrs != INVALID_FILE_ATTRIBUTES && (ipcAttrs & FILE_ATTRIBUTE_DIRECTORY) != 0 ? L"present"
                                                                                           : L"missing");
    // Warn if the legacy per-user DirectShow filter is also registered.
    const std::wstring dsKey = L"Software\\Classes\\CLSID\\{0F241BBE-9594-467C-8A75-FC7EB34C4E83}";
    HKEY dsHandle = nullptr;
    if (RegOpenKeyExW(HKEY_CURRENT_USER, dsKey.c_str(), 0, KEY_READ, &dsHandle) == ERROR_SUCCESS) {
        RegCloseKey(dsHandle);
        Print(L"Note: per-user DirectShow virtual camera is also registered; both cameras share the single-reader "
              L"SHM lock (unregister.ps1 for sinks\\win-vcam if duplicated app entries appear).");
    }

    const HRESULT co = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    (void)co;
    HRESULT hr = MFStartup(MF_VERSION);
    if (FAILED(hr)) {
        Print(L"MFStartup failed: 0x%08X", static_cast<unsigned>(hr));
        CoUninitialize();
        return 1;
    }
    IMFAttributes* attrs = nullptr;
    hr = MFCreateAttributes(&attrs, 1);
    if (SUCCEEDED(hr)) {
        hr = attrs->SetGUID(MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID);
    }
    IMFActivate** devices = nullptr;
    UINT32 count = 0;
    bool found = false;
    if (SUCCEEDED(hr)) {
        hr = MFEnumDeviceSources(attrs, &devices, &count);
    }
    Print(L"Media Foundation video capture devices (%u):", SUCCEEDED(hr) ? count : 0);
    if (SUCCEEDED(hr)) {
        for (UINT32 i = 0; i < count; ++i) {
            WCHAR* name = nullptr;
            UINT32 nameLength = 0;
            WCHAR* link = nullptr;
            UINT32 linkLength = 0;
            devices[i]->GetAllocatedString(MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, &name, &nameLength);
            devices[i]->GetAllocatedString(MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, &link,
                                           &linkLength);
            const std::wstring friendly = name != nullptr ? name : L"(null)";
            if (friendly.find(L"phone-as-webcam") != std::wstring::npos) {
                found = true;
            }
            Print(L"  [%u] %s", i, friendly.c_str());
            Print(L"       %s", link != nullptr ? link : L"(no symbolic link)");
            CoTaskMemFree(name);
            CoTaskMemFree(link);
            devices[i]->Release();
        }
        CoTaskMemFree(devices);
    }
    if (attrs != nullptr) {
        attrs->Release();
    }
    MFShutdown();
    CoUninitialize();
    Print(L"phone-as-webcam MF virtual camera visible: %s", found ? L"YES" : L"NO");
    return found ? 0 : 1;
}

void Usage() {
    Print(L"Usage: phone-as-webcam-vcam-mf <command>");
    Print(L"  register-com [dll-path]   elevated: register media source COM class (HKLM)");
    Print(L"  unregister-com            elevated: remove HKLM COM class registration");
    Print(L"  register-camera           per-user: create and start virtual camera");
    Print(L"  unregister-camera         per-user: stop and remove virtual camera");
    Print(L"  status                    inspect registration and MF device enumeration");
}

}  // namespace

int wmain(int argc, wchar_t** argv) {
    SetConsoleOutputCP(CP_UTF8);
    if (argc < 2) {
        Usage();
        return 2;
    }
    const std::wstring command = argv[1];
    if (command == L"register-com") {
        std::wstring dllPath = argc >= 3 ? argv[2] : (ModuleDir() + L"\\phone_as_webcam_mf_vcam.dll");
        return RegisterCom(dllPath);
    }
    if (command == L"unregister-com") {
        return UnregisterCom();
    }
    if (command == L"register-camera") {
        return RegisterCamera();
    }
    if (command == L"unregister-camera") {
        return UnregisterCamera();
    }
    if (command == L"status") {
        return Status();
    }
    if (command == L"--help" || command == L"-h") {
        Usage();
        return 0;
    }
    Print(L"unknown command: %s", command.c_str());
    Usage();
    return 2;
}
