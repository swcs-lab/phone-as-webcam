// Produces NV12 frames for the Media Foundation virtual camera from the
// host's cross-session file-backed SHM mapping, with black fallback, hold-last
// behavior, automatic host detection/reopen, and scaling to the negotiated
// output geometry.
#pragma once

#include <chrono>
#include <cstdint>
#include <string>
#include <vector>

#include <windows.h>

#include "cross_shm_reader.h"

namespace vcam_mf {

class FrameSource {
public:
    FrameSource() = default;

    // Begins a streaming session at outWidth x outHeight: takes the exclusive
    // reader lock when possible, resets the source frame to black, and keeps
    // retrying the host mapping while absent.
    HRESULT Start(const std::wstring& dir, const std::wstring& name, uint32_t outWidth, uint32_t outHeight);

    // Ends streaming and releases the cross-session reader lock.
    void Stop();

    // Writes one tightly packed NV12 frame converted to outWidth x outHeight
    // into a 2D media buffer (dst/pitch/length from IMF2DBuffer::Lock2D).
    HRESULT WriteFrame(uint8_t* dst, LONG pitch, size_t dstLength, uint32_t* width, uint32_t* height);

private:
    void EnsureReaderOpen();
    void ResetBlack();

    CrossShmReader reader_;
    std::wstring dir_;
    std::wstring name_;
    uint32_t outWidth_ = 1280;
    uint32_t outHeight_ = 720;
    uint32_t sourceWidth_ = 1280;
    uint32_t sourceHeight_ = 720;
    std::vector<uint8_t> sourceNv12_;
    std::vector<uint8_t> outNv12_;
    std::chrono::steady_clock::time_point nextOpenAttempt_{};
};

}  // namespace vcam_mf
