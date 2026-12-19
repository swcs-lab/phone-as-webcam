# phone-as-webcam-media

Decoders and audio playback pipeline:

- `H264Decoder` — OpenH264 decoder for Annex B H.264 access units; outputs
  canonical tightly packed NV12 frames (`width * height` Y bytes + interleaved
  UV `width * height / 2`). Supports reset (fresh OpenH264 instance on next
  decode) and `flush_remaining`. On decode/conversion/flush error the internal
  OpenH264 instance is dropped so the next decode lazily recreates it.
- `OpusDecoder` — `audiopus`/libopus 48 kHz mono decoder; returns i16 PCM.
- `PcmQueue` — lock-free bounded i16 PCM queue (`crossbeam-queue::ArrayQueue`);
  if the producer overruns capacity the oldest samples are overwritten (never
  unbounded latency/memory). Cloning shares the queue; counters expose pushed
  and overflow-dropped sample counts.
- `AudioPipeline` + `DriftConfig` — consumer side: prefill gating (silence until
  the queue reaches `start_fill_samples`), linear interpolation from the input
  rate (48 kHz) to the device rate (e.g. 44.1 kHz), soft watermark drift control
  (deadband ±`max_rate_adjust`, default ±0.5%), and a hard high-watermark trim
  that discards the oldest backlog beyond the limit. `next_sample()` returns
  one mono i16 sample per output frame; `AudioPipelineMonitor` provides
  lock-free counters (total/audio/prefill/underrun frames, trimmed samples,
  trim events, queue pushed/dropped).

The `audiopus_sys` build vendors libopus and uses CMake. The workspace
`.cargo/config.toml` sets `CMAKE_POLICY_VERSION_MINIMUM=3.5` so CMake 4.x
accepts the vendored Opus CMakeLists (this applies workspace-wide to CMake
build scripts; external consumers of `phone-as-webcam-media` need the same environment
variable or a libopus pkg-config install).

No FFmpeg dev headers are required on Windows for H.264/Opus decoding. This
crate's `H264Decoder` is the OpenH264 H.264 software fallback; native HEVC (and
hardware-accelerated H.264/HEVC) is provided by `phone-as-webcam-winmedia`'s
Media Foundation backend, wired in through the host's decoder factory. HEVC
requires an installed Windows HEVC decoder MFT (e.g. HEVC Video Extensions);
use `--codec 2` with the host binary (or `--decoder null` for dump-only HEVC
capture without a decoder).

Notes:

- OpenH264 builds with NASM SIMD when `nasm` is on `PATH`; otherwise
  `openh264-sys2` falls back to scalar C++ (higher CPU use at 1080p). Install
  NASM for release/benchmark builds.
- `openh264 0.9` pulls in `wide 1.8`, so the workspace `rust-version` is 1.90
  (also required for `slice::as_chunks`).
- `H264Decoder` disables OpenH264's automatic per-decode flushing
  (`Flush::NoFlush`) and exposes explicit `flush_remaining()` for stream end.
- OpenH264 is built from bundled source (`source` feature) and libopus is
  statically built for MSVC; review Cisco OpenH264 and Opus license terms when
  distributing binaries.
