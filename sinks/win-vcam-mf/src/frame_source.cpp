#include "frame_source.h"

#include <mferror.h>

#include <cstring>

#include "vcam_convert.h"

namespace vcam_mf {

namespace {
constexpr auto kReaderRetryInterval = std::chrono::milliseconds(250);
}

void FrameSource::ResetBlack() {
    sourceWidth_ = 1280;
    sourceHeight_ = 720;
    const size_t blackSize = static_cast<size_t>(sourceWidth_) * sourceHeight_ * 3 / 2;
    sourceNv12_.assign(blackSize, 0);
    vcam::FillBlackNv12(sourceWidth_, sourceHeight_, sourceNv12_.data());
}

HRESULT FrameSource::Start(const std::wstring& dir, const std::wstring& name, uint32_t outWidth,
                           uint32_t outHeight) {
    Stop();
    if (outWidth == 0 || outHeight == 0 || (outWidth & 1u) != 0 || (outHeight & 1u) != 0) {
        return E_INVALIDARG;
    }
    dir_ = dir;
    name_ = name;
    outWidth_ = outWidth;
    outHeight_ = outHeight;
    ResetBlack();
    nextOpenAttempt_ = std::chrono::steady_clock::time_point{};
    EnsureReaderOpen();
    return S_OK;
}

void FrameSource::Stop() {
    reader_.Close();
    nextOpenAttempt_ = std::chrono::steady_clock::time_point{};
}

void FrameSource::EnsureReaderOpen() {
    if (reader_.IsOpen()) {
        return;
    }
    const auto now = std::chrono::steady_clock::now();
    if (now < nextOpenAttempt_) {
        return;
    }
    if (!reader_.Open(dir_, name_)) {
        nextOpenAttempt_ = now + kReaderRetryInterval;
    } else {
        nextOpenAttempt_ = std::chrono::steady_clock::time_point{};
    }
}

HRESULT FrameSource::WriteFrame(uint8_t* dst, LONG pitch, size_t dstLength, uint32_t* width,
                                uint32_t* height) {
    if (dst == nullptr || width == nullptr || height == nullptr) {
        return E_POINTER;
    }
    EnsureReaderOpen();
    if (reader_.IsOpen()) {
        uint32_t sourceWidth = 0;
        uint32_t sourceHeight = 0;
        const CrossReadResult result = reader_.ReadLatest(&sourceNv12_, &sourceWidth, &sourceHeight);
        if (result == CrossReadResult::NewFrame) {
            sourceWidth_ = sourceWidth;
            sourceHeight_ = sourceHeight;
        } else if (result == CrossReadResult::Error) {
            // Corrupt header/state: drop this reader, keep the last valid frame
            // (or black) flowing, and reacquire the lock on a later retry.
            reader_.Close();
            nextOpenAttempt_ = std::chrono::steady_clock::now() + kReaderRetryInterval;
        }
    }

    const size_t outPixels = static_cast<size_t>(outWidth_) * outHeight_;
    const size_t outSize = outPixels * 3 / 2;
    if (outNv12_.size() != outSize) {
        outNv12_.resize(outSize);
    }
    vcam::FrameFormat format;
    format.format = vcam::PixelFormat::Nv12;
    format.width = outWidth_;
    format.height = outHeight_;
    // ConvertNv12 scales the full source frame (bilinear) into the negotiated
    // output geometry; black input stays limited-range black (Y=16, UV=128).
    vcam::ConvertNv12(sourceNv12_.data(), sourceWidth_, sourceHeight_, outNv12_.data(), format);

    if (pitch < static_cast<LONG>(outWidth_)) {
        return MF_E_INVALIDMEDIATYPE;
    }
    const size_t rowBytes = outWidth_;
    const size_t uvRows = outHeight_ / 2;
    const size_t totalBytes =
        static_cast<size_t>(pitch) * (static_cast<size_t>(outHeight_) + uvRows);
    if (dstLength < totalBytes) {
        return E_INVALIDARG;
    }
    if (static_cast<uint32_t>(pitch) == outWidth_) {
        std::memcpy(dst, outNv12_.data(), outSize);
    } else {
        const size_t stride = static_cast<size_t>(pitch);
        for (uint32_t row = 0; row < outHeight_; ++row) {
            std::memcpy(dst + stride * row, outNv12_.data() + rowBytes * row, rowBytes);
        }
        const uint8_t* uvSrc = outNv12_.data() + rowBytes * outHeight_;
        uint8_t* uvDst = dst + stride * outHeight_;
        for (uint32_t row = 0; row < uvRows; ++row) {
            std::memcpy(uvDst + stride * row, uvSrc + rowBytes * row, rowBytes);
        }
    }
    *width = outWidth_;
    *height = outHeight_;
    return S_OK;
}

}  // namespace vcam_mf
