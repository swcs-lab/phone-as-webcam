// Supported media-type profiles and AM_MEDIA_TYPE helpers.
#pragma once

#include <cstddef>
#include <cstdint>
#include <iterator>

#include <windows.h>
#include <dshow.h>

#include "vcam_convert.h"

namespace vcam {

inline constexpr uint32_t kFrameRate = 30u;
inline constexpr REFERENCE_TIME kFrameInterval100ns = 333333;  // 30 fps (rounded)
inline constexpr uint64_t kFrameIntervalNs = 33333333ull;

struct VideoProfile {
    FrameFormat format;
};

// Enumerated in this order by IEnumMediaTypes and IAMStreamConfig. The first
// entry is the default when neither the caller nor the downstream pin shows a
// preference. All profiles are 30 fps, fixed-size, uncompressed video.
inline constexpr VideoProfile kVideoProfiles[] = {
    {{PixelFormat::Nv12, 1280, 720}},
    {{PixelFormat::Yuy2, 1280, 720}},
    {{PixelFormat::Rgb32, 1280, 720}},
    {{PixelFormat::Rgb24, 1280, 720}},
    {{PixelFormat::Nv12, 640, 480}},
    {{PixelFormat::Yuy2, 640, 480}},
    {{PixelFormat::Rgb32, 640, 480}},
    {{PixelFormat::Rgb24, 640, 480}},
    {{PixelFormat::Nv12, 1920, 1080}},
    {{PixelFormat::Yuy2, 1920, 1080}},
    {{PixelFormat::Rgb32, 1920, 1080}},
    {{PixelFormat::Rgb24, 1920, 1080}},
    {{PixelFormat::Nv12, 640, 360}},
    {{PixelFormat::Yuy2, 640, 360}},
    {{PixelFormat::Rgb32, 640, 360}},
    {{PixelFormat::Rgb24, 640, 360}},
    {{PixelFormat::Nv12, 320, 240}},
    {{PixelFormat::Yuy2, 320, 240}},
    {{PixelFormat::Rgb32, 320, 240}},
    {{PixelFormat::Rgb24, 320, 240}},
};

inline constexpr size_t kVideoProfileCount = std::size(kVideoProfiles);
inline constexpr VideoProfile kDefaultProfile = kVideoProfiles[0];

// Largest frame in the table: 1920x1080 RGB32.
inline constexpr size_t kMaxFrameBytes = 1920u * 1080u * 4u;

// Builds a FORMAT_VideoInfo AM_MEDIA_TYPE for the profile. On success the
// caller owns pmt->pbFormat (free with FreeMediaTypeFields / DeleteMediaType).
bool BuildMediaType(const VideoProfile& profile, AM_MEDIA_TYPE* pmt);

// Frees pbFormat (CoTaskMemFree) and releases pUnk, then zeroes the struct.
void FreeMediaTypeFields(AM_MEDIA_TYPE* pmt);

// Deep-copies an AM_MEDIA_TYPE (caller owns dst and must call
// FreeMediaTypeFields on it).
bool CopyMediaType(const AM_MEDIA_TYPE& src, AM_MEDIA_TYPE* dst);

// Maps a DirectShow video subtype to our pixel format enum.
bool FormatFromSubtype(REFGUID subtype, PixelFormat* out);

// Reads the human-readable frame size in bytes.
inline uint32_t BitsPerPixel(PixelFormat format) {
    switch (format) {
        case PixelFormat::Nv12:
            return 12;
        case PixelFormat::Yuy2:
            return 16;
        case PixelFormat::Rgb32:
            return 32;
        case PixelFormat::Rgb24:
            return 24;
    }
    return 0;
}

}  // namespace vcam
