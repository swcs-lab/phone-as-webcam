// Stable identifiers and environment/default paths for the phone-as-webcam
// Windows 11 Media Foundation virtual camera media source.
#pragma once

#include <guiddef.h>
#include <windows.h>

#include <string>

namespace vcam_mf {

// Media source activation class registered for the virtual camera sourceId.
// {6D8E2A4C-1F5B-4A7E-9C3D-2B8F1E7A5C90}
inline constexpr GUID kClsidSource = {0x6d8e2a4c,
                                      0x1f5b,
                                      0x4a7e,
                                      {0x9c, 0x3d, 0x2b, 0x8f, 0x1e, 0x7a, 0x5c, 0x90}};
inline constexpr wchar_t kSourceClsidString[] = L"{6D8E2A4C-1F5B-4A7E-9C3D-2B8F1E7A5C90}";
inline constexpr wchar_t kSourceDisplayName[] = L"phone-as-webcam MF Virtual Camera Source";

// Friendly name passed to MFCreateVirtualCamera. Microsoft's pipeline appends
// "Windows Virtual Camera" to the supplied friendly name.
inline constexpr wchar_t kVirtualCameraName[] = L"phone-as-webcam";

// Cross-session frame transport published by phone-as-webcam-host.
inline constexpr wchar_t kDefaultShmName[] = L"phone_as_webcam_nv12_v1";
inline constexpr wchar_t kDefaultCrossShmDir[] = L"C:\\ProgramData\\phone-as-webcam\\shm";
inline constexpr wchar_t kCrossShmDirEnv[] = L"PHONE_AS_WEBCAM_CROSS_SHM_DIR";
inline constexpr wchar_t kShmNameEnv[] = L"PHONE_AS_WEBCAM_SHM_NAME";

inline std::wstring EnvOrDefault(const wchar_t* variable, const wchar_t* fallback) {
    const DWORD needed = GetEnvironmentVariableW(variable, nullptr, 0);
    if (needed == 0) {
        return std::wstring(fallback);
    }
    std::wstring value(needed, L'\0');
    const DWORD written = GetEnvironmentVariableW(variable, value.data(), needed);
    if (written == 0 || written >= needed) {
        return std::wstring(fallback);
    }
    value.resize(written);
    return value.empty() ? std::wstring(fallback) : value;
}

// FrameServer does not inherit user environment variables, so the default
// machine-wide IPC directory is used there; in-process tests can override via
// PHONE_AS_WEBCAM_CROSS_SHM_DIR.
inline std::wstring CrossShmDir() {
    return EnvOrDefault(kCrossShmDirEnv, kDefaultCrossShmDir);
}

inline std::wstring ShmName() {
    return EnvOrDefault(kShmNameEnv, kDefaultShmName);
}

inline bool IsElevatedProcess() {
    HANDLE token = nullptr;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &token)) {
        return false;
    }
    TOKEN_ELEVATION elevation = {};
    DWORD size = 0;
    const BOOL ok = GetTokenInformation(token, TokenElevation, &elevation, sizeof(elevation), &size);
    CloseHandle(token);
    return ok != FALSE && elevation.TokenIsElevated != 0;
}

}  // namespace vcam_mf
