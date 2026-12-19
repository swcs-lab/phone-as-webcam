#include "vcam_convert.h"

#include <cstring>
#include <vector>

namespace vcam {

namespace {

constexpr int kWeightSum = 256;

struct Tap {
    uint32_t i0 = 0;
    uint32_t i1 = 0;
    int32_t w0 = kWeightSum;
    int32_t w1 = 0;
};

// Bilinear tap for destination sample `d`, where source position is
//   s = (d + 0.5) * srcCount / centerCount - 0.5   (clamped to [0, srcCount-1]).
// `centerCount` equals the number of destination samples when scaling a plane
// directly, or the luma sample count when mapping a subsampled chroma plane.
Tap MakeTap(uint32_t srcCount, uint32_t centerCount, uint32_t d) {
    const int64_t src = static_cast<int64_t>(srcCount);
    const int64_t centers = static_cast<int64_t>(centerCount);
    // s * 65536 = ((2d+1)*srcCount - centerCount) * 32768 / centerCount.
    const int64_t num = (static_cast<int64_t>(2 * d + 1) * src - centers) * 32768;
    int64_t pos = num / centers;
    const int64_t maxPos = (src - 1) * 65536;
    if (pos < 0) {
        pos = 0;
    } else if (pos > maxPos) {
        pos = maxPos;
    }
    const uint32_t i0 = static_cast<uint32_t>(pos >> 16);
    const uint32_t frac = static_cast<uint32_t>(pos & 0xFFFF);
    const uint32_t i1 = (i0 + 1 < srcCount) ? (i0 + 1) : i0;
    int32_t w1 = static_cast<int32_t>((frac + 128) >> 8);
    if (w1 > kWeightSum) {
        w1 = kWeightSum;
    }
    Tap tap;
    tap.i0 = i0;
    tap.i1 = i1;
    tap.w0 = kWeightSum - w1;
    tap.w1 = w1;
    return tap;
}

inline int SamplePlane(const uint8_t* row0, const uint8_t* row1, const Tap& tx, int32_t wy0, int32_t wy1) {
    const int top = row0[tx.i0] * tx.w0 + row0[tx.i1] * tx.w1;
    const int bottom = row1[tx.i0] * tx.w0 + row1[tx.i1] * tx.w1;
    return (top * wy0 + bottom * wy1 + 32768) >> 16;
}

inline void SampleUv(const uint8_t* uvRow0, const uint8_t* uvRow1, const Tap& tx, int32_t wy0, int32_t wy1,
                     int* u, int* v) {
    const uint32_t o0 = tx.i0 * 2;
    const uint32_t o1 = tx.i1 * 2;
    const int uTop = uvRow0[o0] * tx.w0 + uvRow0[o1] * tx.w1;
    const int vTop = uvRow0[o0 + 1] * tx.w0 + uvRow0[o1 + 1] * tx.w1;
    const int uBottom = uvRow1[o0] * tx.w0 + uvRow1[o1] * tx.w1;
    const int vBottom = uvRow1[o0 + 1] * tx.w0 + uvRow1[o1 + 1] * tx.w1;
    *u = (uTop * wy0 + uBottom * wy1 + 32768) >> 16;
    *v = (vTop * wy0 + vBottom * wy1 + 32768) >> 16;
}

inline uint8_t ClampByte(int value) {
    return static_cast<uint8_t>(value < 0 ? 0 : (value > 255 ? 255 : value));
}

// BT.601 limited-range YUV to RGB (integer fixed point, same coefficients
// used by common NV12 converters).
inline void YuvToRgb(int y, int u, int v, uint8_t* b, uint8_t* g, uint8_t* r) {
    const int c = y - 16;
    const int d = u - 128;
    const int e = v - 128;
    const int rr = (298 * c + 409 * e + 128) >> 8;
    const int gg = (298 * c - 100 * d - 208 * e + 128) >> 8;
    const int bb = (298 * c + 516 * d + 128) >> 8;
    *r = ClampByte(rr);
    *g = ClampByte(gg);
    *b = ClampByte(bb);
}

void ConvertSameSize(const uint8_t* src, uint32_t width, uint32_t height, uint8_t* dst, const FrameFormat& out) {
    const uint8_t* yPlane = src;
    const uint8_t* uvPlane = src + static_cast<size_t>(width) * height;

    switch (out.format) {
        case PixelFormat::Nv12: {
            std::memcpy(dst, src, static_cast<size_t>(width) * height * 3 / 2);
            break;
        }
        case PixelFormat::Yuy2: {
            for (uint32_t y = 0; y < height; ++y) {
                const uint8_t* yRow = yPlane + static_cast<size_t>(y) * width;
                const uint8_t* uvRow = uvPlane + static_cast<size_t>(y / 2) * width;
                uint8_t* d = dst + static_cast<size_t>(y) * width * 2;
                for (uint32_t x = 0; x < width; x += 2) {
                    const uint32_t c = x;  // interleaved U,V at the pair index
                    d[0] = yRow[x];
                    d[1] = uvRow[c];
                    d[2] = yRow[x + 1];
                    d[3] = uvRow[c + 1];
                    d += 4;
                }
            }
            break;
        }
        case PixelFormat::Rgb24:
        case PixelFormat::Rgb32: {
            const uint32_t bpp = (out.format == PixelFormat::Rgb32) ? 4 : 3;
            for (uint32_t y = 0; y < height; ++y) {
                const uint8_t* yRow = yPlane + static_cast<size_t>(y) * width;
                const uint8_t* uvRow = uvPlane + static_cast<size_t>(y / 2) * width;
                // Positive biHeight DIB: logical top row is stored last.
                uint8_t* d = dst + static_cast<size_t>(height - 1 - y) * width * bpp;
                for (uint32_t x = 0; x < width; ++x) {
                    const uint32_t c = (x / 2) * 2;
                    uint8_t b = 0, g = 0, r = 0;
                    YuvToRgb(yRow[x], uvRow[c], uvRow[c + 1], &b, &g, &r);
                    d[x * bpp + 0] = b;
                    d[x * bpp + 1] = g;
                    d[x * bpp + 2] = r;
                    if (bpp == 4) {
                        d[x * bpp + 3] = 0xFF;
                    }
                }
            }
            break;
        }
    }
}

void ConvertScaled(const uint8_t* src, uint32_t srcWidth, uint32_t srcHeight, uint8_t* dst, const FrameFormat& out) {
    const uint32_t dstWidth = out.width;
    const uint32_t dstHeight = out.height;
    const uint32_t chromaSrcWidth = srcWidth / 2;
    const uint32_t chromaSrcHeight = srcHeight / 2;
    const uint32_t dstChromaWidth = dstWidth / 2;
    const uint8_t* yPlane = src;
    const uint8_t* uvPlane = src + static_cast<size_t>(srcWidth) * srcHeight;

    std::vector<Tap> lumaX(dstWidth);
    for (uint32_t x = 0; x < dstWidth; ++x) {
        lumaX[x] = MakeTap(srcWidth, dstWidth, x);
    }
    std::vector<Tap> pairX(dstChromaWidth);
    for (uint32_t k = 0; k < dstChromaWidth; ++k) {
        pairX[k] = MakeTap(chromaSrcWidth, dstChromaWidth, k);
    }

    switch (out.format) {
        case PixelFormat::Nv12: {
            for (uint32_t y = 0; y < dstHeight; ++y) {
                const Tap ry = MakeTap(srcHeight, dstHeight, y);
                const uint8_t* r0 = yPlane + static_cast<size_t>(ry.i0) * srcWidth;
                const uint8_t* r1 = yPlane + static_cast<size_t>(ry.i1) * srcWidth;
                uint8_t* d = dst + static_cast<size_t>(y) * dstWidth;
                for (uint32_t x = 0; x < dstWidth; ++x) {
                    d[x] = static_cast<uint8_t>(SamplePlane(r0, r1, lumaX[x], ry.w0, ry.w1));
                }
            }
            uint8_t* uvDst = dst + static_cast<size_t>(dstWidth) * dstHeight;
            const uint32_t dstChromaHeight = dstHeight / 2;
            for (uint32_t cy = 0; cy < dstChromaHeight; ++cy) {
                const Tap ry = MakeTap(chromaSrcHeight, dstChromaHeight, cy);
                const uint8_t* r0 = uvPlane + static_cast<size_t>(ry.i0) * srcWidth;
                const uint8_t* r1 = uvPlane + static_cast<size_t>(ry.i1) * srcWidth;
                uint8_t* d = uvDst + static_cast<size_t>(cy) * dstWidth;
                for (uint32_t k = 0; k < dstChromaWidth; ++k) {
                    int u = 0, v = 0;
                    SampleUv(r0, r1, pairX[k], ry.w0, ry.w1, &u, &v);
                    d[2 * k] = static_cast<uint8_t>(u);
                    d[2 * k + 1] = static_cast<uint8_t>(v);
                }
            }
            break;
        }
        case PixelFormat::Yuy2: {
            for (uint32_t y = 0; y < dstHeight; ++y) {
                const Tap ly = MakeTap(srcHeight, dstHeight, y);
                const Tap cy = MakeTap(chromaSrcHeight, dstHeight, y);
                const uint8_t* y0 = yPlane + static_cast<size_t>(ly.i0) * srcWidth;
                const uint8_t* y1 = yPlane + static_cast<size_t>(ly.i1) * srcWidth;
                const uint8_t* uv0 = uvPlane + static_cast<size_t>(cy.i0) * srcWidth;
                const uint8_t* uv1 = uvPlane + static_cast<size_t>(cy.i1) * srcWidth;
                uint8_t* d = dst + static_cast<size_t>(y) * dstWidth * 2;
                for (uint32_t k = 0; k < dstChromaWidth; ++k) {
                    const int yy0 = SamplePlane(y0, y1, lumaX[2 * k], ly.w0, ly.w1);
                    const int yy1 = SamplePlane(y0, y1, lumaX[2 * k + 1], ly.w0, ly.w1);
                    int u = 0, v = 0;
                    SampleUv(uv0, uv1, pairX[k], cy.w0, cy.w1, &u, &v);
                    d[4 * k + 0] = static_cast<uint8_t>(yy0);
                    d[4 * k + 1] = static_cast<uint8_t>(u);
                    d[4 * k + 2] = static_cast<uint8_t>(yy1);
                    d[4 * k + 3] = static_cast<uint8_t>(v);
                }
            }
            break;
        }
        case PixelFormat::Rgb24:
        case PixelFormat::Rgb32: {
            const uint32_t bpp = (out.format == PixelFormat::Rgb32) ? 4 : 3;
            std::vector<Tap> pixelX(dstWidth);
            for (uint32_t x = 0; x < dstWidth; ++x) {
                pixelX[x] = MakeTap(chromaSrcWidth, dstWidth, x);
            }
            for (uint32_t y = 0; y < dstHeight; ++y) {
                const Tap ly = MakeTap(srcHeight, dstHeight, y);
                const Tap cy = MakeTap(chromaSrcHeight, dstHeight, y);
                const uint8_t* y0 = yPlane + static_cast<size_t>(ly.i0) * srcWidth;
                const uint8_t* y1 = yPlane + static_cast<size_t>(ly.i1) * srcWidth;
                const uint8_t* uv0 = uvPlane + static_cast<size_t>(cy.i0) * srcWidth;
                const uint8_t* uv1 = uvPlane + static_cast<size_t>(cy.i1) * srcWidth;
                // Positive biHeight DIB: logical top row is stored last.
                uint8_t* d = dst + static_cast<size_t>(dstHeight - 1 - y) * dstWidth * bpp;
                for (uint32_t x = 0; x < dstWidth; ++x) {
                    const int yy = SamplePlane(y0, y1, lumaX[x], ly.w0, ly.w1);
                    int u = 0, v = 0;
                    SampleUv(uv0, uv1, pixelX[x], cy.w0, cy.w1, &u, &v);
                    uint8_t b = 0, g = 0, r = 0;
                    YuvToRgb(yy, u, v, &b, &g, &r);
                    d[x * bpp + 0] = b;
                    d[x * bpp + 1] = g;
                    d[x * bpp + 2] = r;
                    if (bpp == 4) {
                        d[x * bpp + 3] = 0xFF;
                    }
                }
            }
            break;
        }
    }
}

}  // namespace

uint32_t FrameFormat::Stride() const {
    switch (format) {
        case PixelFormat::Nv12:
            return width;
        case PixelFormat::Yuy2:
            return width * 2;
        case PixelFormat::Rgb32:
            return width * 4;
        case PixelFormat::Rgb24:
            return width * 3;
    }
    return width;
}

size_t FrameFormat::FrameSize() const {
    if (format == PixelFormat::Nv12) {
        return static_cast<size_t>(width) * height * 3 / 2;
    }
    return static_cast<size_t>(Stride()) * height;
}

void FillBlackNv12(uint32_t width, uint32_t height, uint8_t* dst) {
    const size_t luma = static_cast<size_t>(width) * height;
    std::memset(dst, 16, luma);
    std::memset(dst + luma, 128, luma / 2);
}

void ConvertNv12(const uint8_t* src, uint32_t srcWidth, uint32_t srcHeight, uint8_t* dst, const FrameFormat& out) {
    if (src == nullptr || dst == nullptr || srcWidth == 0 || srcHeight == 0) {
        return;
    }
    if (srcWidth == out.width && srcHeight == out.height) {
        ConvertSameSize(src, srcWidth, srcHeight, dst, out);
    } else {
        ConvertScaled(src, srcWidth, srcHeight, dst, out);
    }
}

}  // namespace vcam
