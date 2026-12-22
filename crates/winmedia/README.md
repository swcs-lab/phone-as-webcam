# phone-as-webcam-winmedia

Windows Media Foundation decoder backend for `phone-as-webcam`, providing native HEVC and
hardware-accelerated H.264/HEVC decoding to tightly packed NV12 frames. Used by
`phone-as-webcam-host`'s `MediaDecoderFactory` on Windows; other targets compile a stub that
returns `Unsupported`.

## Backend

- **H.264 hardware**: inbox `Microsoft H264 Video Decoder MFT` with a D3D11 device manager
  (`MFT_MESSAGE_SET_D3D_MANAGER`, `MF_LOW_LATENCY=1`). Decoded DXGI NV12 textures are copied
  through a single-slice staging texture and cropped to tightly packed visible dimensions.
- **H.264 fallback**: OpenH264 software decoder in `phone-as-webcam-host::decode`
  (`MediaH264Adapter`). `Auto` falls back only on a failing self-contained IDR (with SPS/PPS)
  before hardware has produced any frame.
- **HEVC**: first synchronous MFT accepting `MFVideoFormat_HEVC` (on the development machine:
  `HEVCVideoExtension` from Microsoft HEVC Video Extensions 2.4.171.0). Hardware is tried
  first with D3D11; if it fails, stays silent before its first frame, or emits a mostly-zero
  corrupt NV12 surface before its first confirmed frame (for example when a GPU driver
  partially decodes a valid tiled stream), the buffered initial access units are replayed on
  the software MFT. No HEVC MFT -> clear error before the host handshake (`install Microsoft
  HEVC Video Extensions`). Software HEVC does not enable low-latency mode and buffers a few
  frames; `flush()` drains them.
- **Parameter sets / geometry**: safe Annex B scanner caches VPS/SPS/PPS, builds
  `MF_MT_MPEG_SEQUENCE_HEADER`, prepends cached sets to bare VCL units, and reconfigures on
  parameter-set changes. Visible geometry is read from `MF_MT_MINIMUM_DISPLAY_APERTURE` /
  `MF_MT_GEOMETRIC_APERTURE`, so coded 1280x736 surfaces yield 1280x720 NV12; resolution
  changes are reported with the new visible dimensions.
- **Threading / COM safety**: decoders are constructed COM-free and enter COM MTA on each
  call (`CoInitializeEx` balanced, `RPC_E_CHANGED_MODE` tolerated); `MFStartup`/`MFShutdown`
  and `CoIncrementMTAUsage` are refcounted for live COM objects. `MfVideoDecoder` is `Send`;
  decoders can be created on the main thread and decoded/reset/flushed on a worker thread.
- **Decode preference**: `DecodePreference::{Auto, Hardware, Software}` (re-exported by the
  host as `VideoDecodeMode` and exposed via `--video-decoder auto|hardware|software`).
- **Metadata**: input access units get strictly increasing `i64` sample timestamps; output
  frames are matched through a bounded timestamp map with monotonic fallback. Non-VCL units
  never shift metadata.

Tests use small synthetic ffmpeg-generated H.264/HEVC fixtures in `tests/fixtures/` (no
personal data). `src/mf/` contains all COM/D3D11 `unsafe` code under `#![deny(unsafe_code)]`
with scoped `#[allow(unsafe_code)]` and `// SAFETY:` comments; the safe Annex B scanner and
tests are in the rest of the crate.

## Test & benchmark

```powershell
cargo test -p phone-as-webcam-winmedia --all-targets
cargo run --release -p phone-as-webcam-winmedia --example decode_bench -- --help
```

Benchmark example supports synthetic fixtures and the local gitignored real-device raw HEVC
capture (`tools/fixtures/raw/session_hevc`) when present. On hardware where the HEVC MFT
decodes the fixture correctly, hardware and software decodes are bit-identical (full-NV12
FNV hashes equal; host test HW-vs-SW Y-plane difference 0.0); when the driver produces a
blank/corrupt hardware surface, `Auto` rejects it and replays the stream on the software
MFT while recording the fallback reason. On AMD Radeon RX 6400, healthy HEVC hardware ran at
~4.8 ms/frame (~209 fps at 1280x720) vs ~1.4 ms/frame software (synchronous D3D11 staging
readback dominates wall time); both exceed 30/60 fps real-time comfortably. GPU engine
counters confirm `video codec 0` activity for H.264/HEVC hardware paths.
