# Workflow: virtual camera, SHM or audio sink change

## Flow

```mermaid
flowchart TD
    A["Read sinks README, SHM contract and sink READMEs/VERIFICATION"] --> B["Change Rust publisher/reader and both C++ cameras together"]
    B --> C{"Area changed"}
    C -->|audio sink| D["Keep 48 kHz mono, device-rate resampling and drift control"]
    C -->|SHM| E["Keep magic, version, three NV12 slots and single-reader lock in sync"]
    C -->|virtual camera| F["Keep unsafe fenced and COM/D3D code audited"]
    D --> G["cargo test --workspace and clippy"]
    E --> H["cross_shm_writer and shm_reader synthetic checks"]
    F --> I["build.ps1 -Clean, register.ps1, selftest or target-app check"]
    G --> J["Report build, registration and test results with Windows build"]
    H --> J
    I --> J
```

## Read first

- [`crates/phone-as-webcam-sinks/README.md`](../../crates/phone-as-webcam-sinks/README.md) — audio sink, triple-buffered NV12 SHM and cross-session mirror contract.
- [`sinks/win-vcam-mf/README.md`](../../sinks/win-vcam-mf/README.md) and its `VERIFICATION.md` — Media Foundation virtual camera (Windows 11 22000+, one-time admin registration, security model).
- [`sinks/win-vcam/README.md`](../../sinks/win-vcam/README.md) — legacy DirectShow filter (Windows 10/11, per-user HKCU, no admin).
- [`sinks/`](../../sinks/) READMEs and `VERIFICATION.md` before touching COM/FrameServer code.
- Rules: [`rules/memory-safety.md`](../rules/memory-safety.md) (unsafe fence), [`rules/privacy-local-first.md`](../rules/privacy-local-first.md).

## SHM contract (shared by Rust and both C++ cameras)

Header magic `0x49524E46`, version 1, three NV12 slots, `state = (middle << 2) | reader_slot`, single-reader lock. Read the sinks README before changing anything here; changes must stay in sync across the Rust publisher/reader and both C++ cameras.

## Steps

1. Make the change in the owning layer: `sinks/src/{audio,shm}.rs`, `winmedia/src/`, or the matching `sinks/win-vcam*` sources. Keep `unsafe` scoped, documented and audited; do not widen the crate boundaries (`#![deny(unsafe_code)]` with narrow `#[allow(unsafe_code)]` helpers in `sinks`/`winmedia`).
2. Audio: 48 kHz mono → output device rate with watermark drift control; mono→stereo mapping belongs in the sink, not the decoder. Do not claim virtual-microphone support — meeting apps still need a virtual audio cable until FR-002.
3. Add or update tests where the logic is pure; for COM/Media Foundation changes include a manual verification recipe.
4. Build, register (if needed) and check:
   - MF (`Windows 11 22H2+` / build 22000+): `build.ps1 -Clean`, `register.ps1` (one-time UAC), `\.\build\bin\mf-vcam-selftest.exe`, then a target app (Windows Camera, Chromium, OBS).
   - Legacy DirectShow: `build.ps1 -Clean`, `register.ps1`, target app check.
   - On Windows 11 22H2+ the MF camera also appears to DirectShow apps; keep only one registered during normal testing to avoid duplicate camera entries. Unregister with the matching `unregister.ps1`.
5. Synthetic checks without a phone: `cargo run -p phone-as-webcam-sinks --example cross_shm_writer -- C:\ProgramData\phone-as-webcam\shm phone_as_webcam_nv12_v1 15 1280 720` and `cargo run -p phone-as-webcam-sinks --example shm_reader -- phone_as_webcam_nv12_v1 5`.
6. Verify the Rust workspace: `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`. Report exactly what you built/registered/tested and on which Windows build.

## Notes and traps

- MF registration writes to `%ProgramFiles%\phone-as-webcam`, an HKLM COM class and `C:\ProgramData\phone-as-webcam\shm` (one-time UAC/admin). The DirectShow filter is per-user HKCU and admin-free. Cross-session mirroring only activates when the IPC directory exists (`PHONE_AS_WEBCAM_CROSS_SHM_DIR` overrides for tests).
- HEVC requires an installed HEVC decoder MFT; do not assume it exists.
