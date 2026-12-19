#include "vcam_caps.h"

#include <cstring>

namespace vcam {

bool FormatFromSubtype(REFGUID subtype, PixelFormat* out) {
    if (out == nullptr) {
        return false;
    }
    if (subtype == MEDIASUBTYPE_NV12) {
        *out = PixelFormat::Nv12;
        return true;
    }
    if (subtype == MEDIASUBTYPE_YUY2) {
        *out = PixelFormat::Yuy2;
        return true;
    }
    if (subtype == MEDIASUBTYPE_RGB32) {
        *out = PixelFormat::Rgb32;
        return true;
    }
    if (subtype == MEDIASUBTYPE_RGB24) {
        *out = PixelFormat::Rgb24;
        return true;
    }
    return false;
}

bool BuildMediaType(const VideoProfile& profile, AM_MEDIA_TYPE* pmt) {
    if (pmt == nullptr) {
        return false;
    }
    std::memset(pmt, 0, sizeof(*pmt));
    const FrameFormat& fmt = profile.format;

    pmt->majortype = MEDIATYPE_Video;
    switch (fmt.format) {
        case PixelFormat::Nv12:
            pmt->subtype = MEDIASUBTYPE_NV12;
            break;
        case PixelFormat::Yuy2:
            pmt->subtype = MEDIASUBTYPE_YUY2;
            break;
        case PixelFormat::Rgb32:
            pmt->subtype = MEDIASUBTYPE_RGB32;
            break;
        case PixelFormat::Rgb24:
            pmt->subtype = MEDIASUBTYPE_RGB24;
            break;
    }
    const size_t frameSize = fmt.FrameSize();
    pmt->bFixedSizeSamples = TRUE;
    pmt->bTemporalCompression = FALSE;
    pmt->lSampleSize = static_cast<LONG>(frameSize);
    pmt->formattype = FORMAT_VideoInfo;
    pmt->pUnk = nullptr;
    pmt->cbFormat = sizeof(VIDEOINFOHEADER);
    pmt->pbFormat = static_cast<BYTE*>(CoTaskMemAlloc(sizeof(VIDEOINFOHEADER)));
    if (pmt->pbFormat == nullptr) {
        pmt->cbFormat = 0;
        return false;
    }
    std::memset(pmt->pbFormat, 0, sizeof(VIDEOINFOHEADER));
    auto* vih = reinterpret_cast<VIDEOINFOHEADER*>(pmt->pbFormat);
    vih->rcSource.left = 0;
    vih->rcSource.top = 0;
    vih->rcSource.right = static_cast<LONG>(fmt.width);
    vih->rcSource.bottom = static_cast<LONG>(fmt.height);
    vih->rcTarget = vih->rcSource;
    vih->dwBitRate = static_cast<DWORD>(frameSize * 8u * kFrameRate);
    vih->dwBitErrorRate = 0;
    vih->AvgTimePerFrame = kFrameInterval100ns;

    BITMAPINFOHEADER& bmi = vih->bmiHeader;
    bmi.biSize = sizeof(BITMAPINFOHEADER);
    bmi.biWidth = static_cast<LONG>(fmt.width);
    // Positive biHeight. YUV formats store rows top-down; RGB formats follow
    // the DIB convention (bottom-up) and ConvertNv12 stores RGB rows reversed.
    bmi.biHeight = static_cast<LONG>(fmt.height);
    bmi.biPlanes = 1;
    bmi.biBitCount = static_cast<WORD>(BitsPerPixel(fmt.format));
    switch (fmt.format) {
        case PixelFormat::Nv12:
            bmi.biCompression = MEDIASUBTYPE_NV12.Data1;
            break;
        case PixelFormat::Yuy2:
            bmi.biCompression = MEDIASUBTYPE_YUY2.Data1;
            break;
        case PixelFormat::Rgb32:
        case PixelFormat::Rgb24:
            bmi.biCompression = BI_RGB;
            break;
    }
    bmi.biSizeImage = static_cast<DWORD>(frameSize);
    bmi.biXPelsPerMeter = 0;
    bmi.biYPelsPerMeter = 0;
    bmi.biClrUsed = 0;
    bmi.biClrImportant = 0;
    return true;
}

void FreeMediaTypeFields(AM_MEDIA_TYPE* pmt) {
    if (pmt == nullptr) {
        return;
    }
    if (pmt->pbFormat != nullptr) {
        CoTaskMemFree(pmt->pbFormat);
        pmt->pbFormat = nullptr;
    }
    if (pmt->pUnk != nullptr) {
        pmt->pUnk->Release();
        pmt->pUnk = nullptr;
    }
    pmt->cbFormat = 0;
}

bool CopyMediaType(const AM_MEDIA_TYPE& src, AM_MEDIA_TYPE* dst) {
    if (dst == nullptr) {
        return false;
    }
    std::memset(dst, 0, sizeof(*dst));
    dst->majortype = src.majortype;
    dst->subtype = src.subtype;
    dst->bFixedSizeSamples = src.bFixedSizeSamples;
    dst->bTemporalCompression = src.bTemporalCompression;
    dst->lSampleSize = src.lSampleSize;
    dst->formattype = src.formattype;
    dst->pUnk = src.pUnk;
    if (dst->pUnk != nullptr) {
        dst->pUnk->AddRef();
    }
    if (src.cbFormat > 0 && src.pbFormat != nullptr) {
        dst->pbFormat = static_cast<BYTE*>(CoTaskMemAlloc(src.cbFormat));
        if (dst->pbFormat == nullptr) {
            if (dst->pUnk != nullptr) {
                dst->pUnk->Release();
                dst->pUnk = nullptr;
            }
            return false;
        }
        std::memcpy(dst->pbFormat, src.pbFormat, src.cbFormat);
        dst->cbFormat = src.cbFormat;
    }
    return true;
}

}  // namespace vcam
