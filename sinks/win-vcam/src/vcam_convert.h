// NV12 scaling / color conversion helpers for the virtual camera pin.
#pragma once

#include <cstddef>
#include <cstdint>

namespace vcam {

enum class PixelFormat : uint32_t {
    Nv12 = 0,
    Yuy2 = 1,
    Rgb32 = 2,
    Rgb24 = 3,
};

struct FrameFormat {
    PixelFormat format = PixelFormat::Nv12;
    uint32_t width = 1280;
    uint32_t height = 720;

    uint32_t Stride() const;
    size_t FrameSize() const;

    bool operator==(const FrameFormat&) const = default;
};

// Fills a tightly packed NV12 buffer with limited-range black (Y=16, UV=128).
void FillBlackNv12(uint32_t width, uint32_t height, uint8_t* dst);

// Converts tightly packed NV12 (srcWidth x srcHeight, even dimensions) to the
// requested packed output format and dimensions. The output layout matches the
// DirectShow media types built by the pin:
//   NV12  : Y plane then interleaved UV plane, top-down rows, stride = width
//   YUY2  : Y0 U Y1 V packed pairs, top-down rows, stride = width * 2
//   RGB32 : B,G,R,0xFF pixels, top-down logical image stored bottom-up (DIB,
//           positive biHeight), stride = width * 4
//   RGB24 : B,G,R pixels, top-down logical image stored bottom-up (DIB,
//           positive biHeight), stride = width * 3
void ConvertNv12(const uint8_t* src, uint32_t srcWidth, uint32_t srcHeight, uint8_t* dst, const FrameFormat& out);

}  // namespace vcam
