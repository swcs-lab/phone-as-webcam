// Stable identifiers for the phone-as-webcam DirectShow virtual camera.
#pragma once

#include <guiddef.h>

namespace vcam {

// {0F241BBE-9594-467C-8A75-FC7EB34C4E83}
inline constexpr GUID kClsidVcamFilter = {0x0f241bbe,
                                          0x9594,
                                          0x467c,
                                          {0x8a, 0x75, 0xfc, 0x7e, 0xb3, 0x4c, 0x4e, 0x83}};

inline constexpr wchar_t kFriendlyName[] = L"phone-as-webcam Virtual Camera";
inline constexpr wchar_t kFilterClsidString[] = L"{0F241BBE-9594-467C-8A75-FC7EB34C4E83}";
// VideoInputDeviceCategory {860BB310-5D01-11d0-BD3B-00A0C911CE86}
inline constexpr wchar_t kCategoryClsidString[] = L"{860BB310-5D01-11d0-BD3B-00A0C911CE86}";
inline constexpr wchar_t kPinId[] = L"Output";

}  // namespace vcam
