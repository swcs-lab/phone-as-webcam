//! Command-line argument parsing for the `phone-as-webcam` host CLI.

use std::path::PathBuf;

use phone_as_webcam_transport::Uid;

use crate::decode::VideoDecodeMode;

/// How the host sends `0x09` timing acknowledgements for incoming `0x08` frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AckMode {
    /// Reference-host style: the video worker sends `0x09` right before decoding
    /// a queued frame (config-only access units are coalesced with their IDR).
    DecodeStart,
    /// Send `0x09` immediately when `0x08` is received in the RX thread.
    Receive,
}

/// Decoder implementation selected for the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecoderKind {
    /// Native decode: Media Foundation hardware H.264/HEVC with software
    /// fallback (`OpenH264` H.264 fallback) + `libopus` Opus audio decoding.
    Native,
    /// Phase 2A null decoders (counts and raw dumps only, no decode).
    Null,
}

/// Audio playback output selection.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum AudioOutputMode {
    /// Decode/count audio only; do not open an output device.
    None,
    /// Play to the system default output device.
    #[default]
    Default,
    /// Play to the first output device whose name contains this substring.
    Device(String),
}

/// Video frame sink selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VideoSinkMode {
    /// Decode/count frames only (no output sink).
    None,
    /// Publish canonical NV12 frames to the triple-buffered shared-memory
    /// publisher (`--shm-name`).
    #[default]
    Shm,
}

/// Default shared-memory name for the NV12 frame publisher.
pub const DEFAULT_SHM_NAME: &str = "phone_as_webcam_nv12_v1";
/// Secondary NV12 mapping used by the native desktop preview when
/// `--stdin-control` is enabled (keeps the single-reader camera mapping free
/// for the macOS camera feeder).
pub const DEFAULT_PREVIEW_SHM_NAME: &str = "phone_as_webcam_preview_v1";

/// Parsed host configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct HostConfig {
    pub connect: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f32>,
    pub codec_raw: u32,
    pub audio: bool,
    pub passcode: Option<String>,
    /// Session duration in seconds; `None` (or 0 on CLI) runs until the peer
    /// closes or another stop condition occurs.
    pub seconds: Option<u64>,
    pub dump_dir: Option<PathBuf>,
    pub ack_mode: AckMode,
    pub decoder: DecoderKind,
    /// Video decoder acceleration preference for the native decoder.
    pub video_decoder: VideoDecodeMode,
    pub audio_output: AudioOutputMode,
    pub video_sink: VideoSinkMode,
    pub shm_name: String,
    pub queue_bytes: usize,
    pub read_timeout_ms: u64,
    pub connect_timeout_ms: u64,
    pub write_timeout_ms: u64,
    /// Close the session after this many milliseconds without a complete
    /// frame (0 disables). Defaults to 10 s on macOS and disabled elsewhere.
    pub idle_timeout_ms: u64,
    /// Read newline-separated control commands from stdin and emit JSON
    /// `[status]` lines to stdout (used by the macOS desktop front-end).
    pub stdin_control: bool,
    /// Record per-frame host monotonic video latency stages and emit
    /// `latency*` summary lines (off by default).
    pub profile_latency: bool,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            connect: String::new(),
            width: None,
            height: None,
            fps: None,
            codec_raw: 1,
            audio: true,
            passcode: None,
            seconds: Some(10),
            dump_dir: None,
            ack_mode: AckMode::DecodeStart,
            decoder: DecoderKind::Native,
            video_decoder: VideoDecodeMode::Auto,
            audio_output: AudioOutputMode::Default,
            video_sink: VideoSinkMode::Shm,
            shm_name: DEFAULT_SHM_NAME.to_owned(),
            queue_bytes: 7_000_064,
            read_timeout_ms: 500,
            connect_timeout_ms: 5_000,
            write_timeout_ms: 2_000,
            #[cfg(target_os = "macos")]
            idle_timeout_ms: 10_000,
            #[cfg(not(target_os = "macos"))]
            idle_timeout_ms: 0,
            stdin_control: false,
            profile_latency: false,
        }
    }
}

/// Enabled discovery sources for `phone-as-webcam discover`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiscoverSources {
    pub adb: bool,
    pub udp: bool,
    pub dns_sd: bool,
}

impl DiscoverSources {
    /// All discovery sources enabled (the default).
    pub const ALL: Self = Self {
        adb: true,
        udp: true,
        dns_sd: true,
    };

    /// Whether at least one discovery source is enabled.
    #[must_use]
    pub const fn any_enabled(self) -> bool {
        self.adb || self.udp || self.dns_sd
    }

    /// Number of enabled discovery sources.
    #[must_use]
    pub fn count_enabled(self) -> usize {
        usize::from(self.adb) + usize::from(self.udp) + usize::from(self.dns_sd)
    }
}

impl Default for DiscoverSources {
    fn default() -> Self {
        Self::ALL
    }
}

/// Parsed configuration for `phone-as-webcam discover`.
#[derive(Debug, Clone, PartialEq)]
pub struct DiscoverConfig {
    /// Discovery timeout in seconds (always greater than zero).
    pub discover_seconds: u64,
    /// Enabled discovery sources.
    pub sources: DiscoverSources,
    /// Explicit `adb` executable path or bare name; `None` searches `PATH`.
    pub adb_path: Option<PathBuf>,
    /// Stop discovery as soon as this UID has a reachable session target and
    /// run a session against it.
    pub connect_uid: Option<Uid>,
    /// Session options used with `connect_uid`; `connect` is filled in from the
    /// discovered peer's session target after discovery completes.
    pub session: Option<HostConfig>,
}

impl Default for DiscoverConfig {
    fn default() -> Self {
        Self {
            discover_seconds: 5,
            sources: DiscoverSources::ALL,
            adb_path: None,
            connect_uid: None,
            session: None,
        }
    }
}

/// Options for `phone-as-webcam doctor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DoctorOptions {
    /// Attempt the unelevated per-user virtual-camera re-registration repair.
    pub fix: bool,
    /// Emit a single-line JSON report instead of human-readable text.
    pub json: bool,
}

/// Top-level CLI command.
#[derive(Debug, Clone, PartialEq)]
pub enum CliCommand {
    /// Print help and exit.
    Help,
    /// List available audio output devices and exit (`audio-devices`).
    ListAudioDevices,
    /// Diagnose the Windows virtual-camera stack (`doctor`).
    Doctor(DoctorOptions),
    /// Direct-TCP session mode (`--connect <host:port>`).
    Direct(HostConfig),
    /// Discovery/USB mode (`discover ...`).
    Discover(DiscoverConfig),
}

pub const HELP: &str = "\
phone-as-webcam - clean-room webcam desktop receiver (direct TCP + discovery/USB)
P.A.W. · Nothing in between.

USAGE:
  phone-as-webcam --connect <host:port> [OPTIONS]
  phone-as-webcam discover [DISCOVERY OPTIONS] [SESSION OPTIONS WITH --connect-uid]
  phone-as-webcam doctor [--fix] [--json]

  audio-devices             List audio output devices (name, default format) and exit;
                             virtual-cable outputs are tagged [microphone]

  doctor                    Diagnose the Windows virtual-camera stack (OS build,
                             installed DLL/COM registration, IPC dir, per-user MF
                             camera visibility, legacy DirectShow state). Prints
                             [✓]/[!]/[✗] checks like `flutter doctor`; exits 1 if a
                             required check fails.
    --fix                    Re-register the per-user MF camera when it is not
                             visible (no Administrator needed)
    --json                   Machine-readable JSON report

DIRECT MODE OPTIONS:
  --connect <host:port>      Phone TCP 4699 endpoint (required)
  --width <W> --height <H>   Select an advertised format (both required together)
  --fps <F>                  Override selected fps (finite >= 1)
  --codec <1|2>              1 = H.264 (default), 2 = HEVC (requires a Windows
                             HEVC decoder MFT, e.g. HEVC Video Extensions)
  --audio <0|1>              Request Opus audio capture (default 1)
  --passcode <string>        Reply to a 0x17 passcode challenge
  --seconds <N>              Stop after N seconds; 0 = until peer closes (default 10)
  --dump <dir>               Save video.h264/.hevc (Annex B), audio_opus.bin
                             (u32le-length-prefixed), and summary.txt
  --ack-mode <mode>          decode-start (default, reference behavior) or receive
  --decoder <native|null>    native = hardware-accelerated H.264/HEVC decode
                             (Media Foundation on Windows, VideoToolbox on
                             macOS) with OpenH264 software fallback + Opus
                             audio decoding (default);
                             null = count/dump only (Phase 2A diagnostics);
                             null disables video/audio sinks regardless of
                             --video-sink/--audio-output
  --video-decoder <mode>     auto (default), hardware, or software video decode
                             preference for the native decoder (aliases hw/sw)
  --audio-output <mode>      default (system output device), none, or a
                             case-insensitive device-name substring
                             (e.g. VB-Audio or VA2432); for a virtual
                             microphone choose the cable's render endpoint
                             (for example --audio-output \"CABLE Input\") and
                             select its capture endpoint in the meeting app;
                             if the requested output cannot be opened a warning
                             is printed and the session continues without
                             audio playback
  --video-sink <none|shm>    shm (default) = publish decoded NV12 frames to a
                             triple-buffered named shared-memory mapping;
                             none = decode/count only
  --shm-name <name>          Shared-memory name for --video-sink shm
                             (default phone_as_webcam_nv12_v1; 1-128 chars from
                             ASCII letters, digits, '_', '-', '.', not ending
                             with '.', and not a Windows reserved device name)
  --queue-bytes <N>          Compressed video queue cap in bytes (default 7000064)
  --read-timeout-ms <N>      Socket read timeout (default 500)
  --connect-timeout-ms <N>   TCP connect timeout (default 5000)
  --write-timeout-ms <N>     Socket write timeout (default 2000)
  --idle-timeout-ms <N>      Close after N ms without a complete frame; 0
                             disables (default 10000 on macOS, 0 elsewhere)
  --stdin-control            Read control commands from stdin and emit JSON
                             [status] lines to stdout (macOS desktop app)
  --profile-latency          Record per-frame host monotonic latency stages
                             (RX->enqueue, queue wait, decode, handoff, SHM
                             publish) and emit p50/p95/p99 latency lines in
                             the session summary; off by default

DISCOVER MODE:
  phone-as-webcam discover [OPTIONS]
  Starts UDP multicast discovery (port 4698), DNS-SD browsing
  (_iriunwebcam._tcp.local.), and the ADB USB watcher as enabled, merges all
  events into one peer table, waits up to the discovery timeout, prints the
  discovered peers, and exits. A missing adb or a per-adapter multicast failure
  is reported as a warning and does not abort the remaining sources. Shutdown
  removes only forwards created by this run and never calls `adb kill-server`.

  --seconds <N>              Discovery timeout in seconds (default 5; must be > 0)
  --discover-seconds <N>     Discovery timeout in seconds (default 5; must be > 0)
  --no-udp                   Disable UDP multicast discovery
  --no-dns-sd                Disable DNS-SD browsing
  --no-adb                   Disable ADB USB discovery
  --adb-path <path>          Explicit adb executable or name on PATH
                             (cannot be combined with --no-adb)
  --connect-uid <32-hex UID> Stop discovery as soon as this UID has a reachable
                             session target, print peers, then run a session to
                             the target. Prefers the ADB forward
                             127.0.0.1:<adb_port> when the peer came from ADB;
                             otherwise uses its direct IPv4/IPv6 session address.
                             Exits nonzero if the UID is not found within the
                             discovery timeout.

  --run-seconds <N>          Session duration with --connect-uid; 0 = until
                             peer closes (default 10)
  --width <W> --height <H>   With --connect-uid: select advertised format
  --fps <F>                  With --connect-uid: override selected fps
  --codec <1|2>              With --connect-uid: 1 = H.264, 2 = HEVC
  --audio <0|1>              With --connect-uid: request Opus audio (default 1)
  --passcode <string>        With --connect-uid: answer a 0x17 challenge
  --dump <dir>               With --connect-uid: save raw media dumps
  --ack-mode <mode>          With --connect-uid: decode-start or receive
  --decoder <native|null>    With --connect-uid: native (default) or null decoder
  --video-decoder <mode>     With --connect-uid: auto (default), hardware, software
  --audio-output <mode>      With --connect-uid: default, none, or device substring
  --video-sink <none|shm>    With --connect-uid: shm (default) or none
  --shm-name <name>          With --connect-uid: shared-memory mapping name
  --queue-bytes <N>          With --connect-uid: compressed queue cap in bytes
  --read-timeout-ms <N>      With --connect-uid: socket read timeout
  --connect-timeout-ms <N>   With --connect-uid: TCP connect timeout
  --write-timeout-ms <N>     With --connect-uid: socket write timeout
  --idle-timeout-ms <N>      With --connect-uid: idle close timeout (0 = off)
  --stdin-control            With --connect-uid: stdin control + [status] lines
  --profile-latency          With --connect-uid: record per-frame host latency
                             stages and emit latency lines in the summary

  --help, -h                 Show this help

  Discover-mode timeout note: --seconds names the discovery timeout when no
  session is requested. Together with --connect-uid it is rejected as ambiguous;
  use --discover-seconds for the discovery timeout and --run-seconds for the
  session duration. Session options in discover mode require --connect-uid.
  Ctrl-C stops discovery or the session cleanly and removes this run's own ADB
  forwards (never calls `adb kill-server`).

The native decoder uses Windows Media Foundation or macOS VideoToolbox
hardware-accelerated H.264 and HEVC decoding with automatic software fallback
(OpenH264 for H.264; on Windows HEVC needs a registered HEVC decoder MFT, e.g.
HEVC Video Extensions, and on macOS an unavailable HEVC decoder falls back to
an H.264 handshake) and libopus for Opus audio. Decoded video frames are
delivered through a small bounded frame queue to a triple-buffered NV12
shared-memory publisher (video-sink=shm) that consumer shims can read; on macOS
this feeds the P.A.W. camera system extension through paw-camera-feed. Decoded
Opus audio is resampled with watermark/clock-drift control and played through
cpal (audio-output); on macOS it is also published to the PhoneAsWebcamMic HAL plug-in
shared-memory ring. Raw media can still be dumped for offline verification.
Decode/sink implementations plug in via crates/host/src/decode.rs and
crates/sinks.
";

/// Parse arguments (excluding argv[0]) for direct or discover mode.
///
/// Returns [`CliCommand::Help`] when help was requested.
///
/// # Errors
/// Returns a human-readable argument error.
pub fn parse_cli<I>(args: I) -> Result<CliCommand, String>
where
    I: IntoIterator<Item = String>,
{
    let mut args = args.into_iter().peekable();
    if args.peek().is_some_and(|first| first == "audio-devices") {
        let _ = args.next();
        return match args.next() {
            None => Ok(CliCommand::ListAudioDevices),
            Some(extra) if extra == "--help" || extra == "-h" => Ok(CliCommand::Help),
            Some(extra) => Err(format!(
                "unexpected argument after 'audio-devices': {extra}"
            )),
        };
    }
    if args.peek().is_some_and(|first| first == "doctor") {
        let _ = args.next();
        return match parse_doctor_args(args)? {
            Some(options) => Ok(CliCommand::Doctor(options)),
            None => Ok(CliCommand::Help),
        };
    }
    if args.peek().is_some_and(|first| first == "discover") {
        let _ = args.next();
        return match parse_discover_args(args)? {
            Some(cfg) => Ok(CliCommand::Discover(cfg)),
            None => Ok(CliCommand::Help),
        };
    }
    match parse_args(args)? {
        Some(cfg) => Ok(CliCommand::Direct(cfg)),
        None => Ok(CliCommand::Help),
    }
}

fn parse_doctor_args<I>(args: I) -> Result<Option<DoctorOptions>, String>
where
    I: IntoIterator<Item = String>,
{
    let mut options = DoctorOptions::default();
    for arg in args {
        match arg.as_str() {
            "--help" | "-h" => return Ok(None),
            "--fix" => options.fix = true,
            "--json" => options.json = true,
            other => return Err(format!("unexpected argument after 'doctor': {other}")),
        }
    }
    Ok(Some(options))
}

/// Parse direct-mode arguments (excluding argv[0]). Returns `Ok(None)` when
/// help was requested.
///
/// # Errors
/// Returns a human-readable argument error.
pub fn parse_args<I>(args: I) -> Result<Option<HostConfig>, String>
where
    I: IntoIterator<Item = String>,
{
    let mut cfg = HostConfig::default();
    let mut width_set = false;
    let mut height_set = false;
    let mut args = args.into_iter().peekable();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => return Ok(None),
            "--connect" => cfg.connect = next_value(&mut args, "--connect")?,
            "--width" => {
                cfg.width = Some(parse_u32(&next_value(&mut args, "--width")?, "--width")?);
                width_set = true;
            }
            "--height" => {
                cfg.height = Some(parse_u32(&next_value(&mut args, "--height")?, "--height")?);
                height_set = true;
            }
            "--fps" => cfg.fps = Some(parse_fps(&next_value(&mut args, "--fps")?)?),
            "--codec" => cfg.codec_raw = parse_codec(&next_value(&mut args, "--codec")?)?,
            "--audio" => cfg.audio = parse_audio(&next_value(&mut args, "--audio")?)?,
            "--passcode" => cfg.passcode = Some(next_value(&mut args, "--passcode")?),
            "--seconds" => {
                cfg.seconds = parse_seconds(&next_value(&mut args, "--seconds")?, "--seconds")?;
            }
            "--dump" => cfg.dump_dir = Some(PathBuf::from(next_value(&mut args, "--dump")?)),
            "--ack-mode" => {
                cfg.ack_mode = parse_ack_mode(&next_value(&mut args, "--ack-mode")?)?;
            }
            "--decoder" => {
                cfg.decoder = parse_decoder(&next_value(&mut args, "--decoder")?)?;
            }
            "--video-decoder" => {
                cfg.video_decoder =
                    parse_video_decoder(&next_value(&mut args, "--video-decoder")?)?;
            }
            "--audio-output" => {
                cfg.audio_output = parse_audio_output(&next_value(&mut args, "--audio-output")?)?;
            }
            "--video-sink" => {
                cfg.video_sink = parse_video_sink(&next_value(&mut args, "--video-sink")?)?;
            }
            "--shm-name" => {
                cfg.shm_name = parse_shm_name(&next_value(&mut args, "--shm-name")?)?;
            }
            "--queue-bytes" => {
                cfg.queue_bytes =
                    parse_usize(&next_value(&mut args, "--queue-bytes")?, "--queue-bytes")?;
            }
            "--read-timeout-ms" => {
                cfg.read_timeout_ms = parse_u64(
                    &next_value(&mut args, "--read-timeout-ms")?,
                    "--read-timeout-ms",
                )?;
            }
            "--connect-timeout-ms" => {
                cfg.connect_timeout_ms = parse_u64(
                    &next_value(&mut args, "--connect-timeout-ms")?,
                    "--connect-timeout-ms",
                )?;
            }
            "--write-timeout-ms" => {
                cfg.write_timeout_ms = parse_u64(
                    &next_value(&mut args, "--write-timeout-ms")?,
                    "--write-timeout-ms",
                )?;
            }
            "--idle-timeout-ms" => {
                cfg.idle_timeout_ms = parse_u64(
                    &next_value(&mut args, "--idle-timeout-ms")?,
                    "--idle-timeout-ms",
                )?;
            }
            "--stdin-control" => cfg.stdin_control = true,
            "--profile-latency" => cfg.profile_latency = true,
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    let trimmed_connect = cfg.connect.trim().to_owned();
    if trimmed_connect.is_empty() {
        return Err("--connect <host:port> is required".to_owned());
    }
    cfg.connect = trimmed_connect;
    validate_session_options(&cfg, width_set, height_set)?;
    Ok(Some(cfg))
}

fn parse_discover_args<I>(args: I) -> Result<Option<DiscoverConfig>, String>
where
    I: IntoIterator<Item = String>,
{
    let mut discover_seconds: Option<u64> = None;
    let mut seconds_alias: Option<u64> = None;
    let mut sources = DiscoverSources::ALL;
    let mut adb_path: Option<PathBuf> = None;
    let mut connect_uid: Option<Uid> = None;
    let mut session = HostConfig::default();
    let mut width_set = false;
    let mut height_set = false;
    let mut first_session_flag: Option<&'static str> = None;
    let mut args = args.into_iter().peekable();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => return Ok(None),
            "--discover-seconds" => {
                let secs = parse_positive_seconds(
                    &next_value(&mut args, "--discover-seconds")?,
                    "--discover-seconds",
                )?;
                if discover_seconds.replace(secs).is_some() {
                    return Err("--discover-seconds was given more than once".to_owned());
                }
            }
            "--seconds" => {
                let secs =
                    parse_positive_seconds(&next_value(&mut args, "--seconds")?, "--seconds")?;
                if seconds_alias.replace(secs).is_some() {
                    return Err("--seconds was given more than once".to_owned());
                }
            }
            "--run-seconds" => {
                session.seconds =
                    parse_seconds(&next_value(&mut args, "--run-seconds")?, "--run-seconds")?;
                mark_session_flag(&mut first_session_flag, "--run-seconds");
            }
            "--adb-path" => {
                let value = next_value(&mut args, "--adb-path")?;
                if value.trim().is_empty() {
                    return Err("--adb-path must not be empty".to_owned());
                }
                adb_path = Some(PathBuf::from(value));
            }
            "--no-adb" => sources.adb = false,
            "--no-udp" => sources.udp = false,
            "--no-dns-sd" => sources.dns_sd = false,
            "--connect-uid" => {
                let value = next_value(&mut args, "--connect-uid")?;
                let uid = Uid::from_hex(value.trim()).map_err(|_| {
                    format!("--connect-uid must be exactly 32 hex characters, got '{value}'")
                })?;
                connect_uid = Some(uid);
            }
            "--connect" => {
                return Err(
                    "--connect is not valid in discover mode; use --connect-uid <UID> or run direct mode without 'discover'"
                        .to_owned(),
                );
            }
            "--width" => {
                session.width = Some(parse_u32(&next_value(&mut args, "--width")?, "--width")?);
                width_set = true;
                mark_session_flag(&mut first_session_flag, "--width");
            }
            "--height" => {
                session.height = Some(parse_u32(&next_value(&mut args, "--height")?, "--height")?);
                height_set = true;
                mark_session_flag(&mut first_session_flag, "--height");
            }
            "--fps" => {
                session.fps = Some(parse_fps(&next_value(&mut args, "--fps")?)?);
                mark_session_flag(&mut first_session_flag, "--fps");
            }
            "--codec" => {
                session.codec_raw = parse_codec(&next_value(&mut args, "--codec")?)?;
                mark_session_flag(&mut first_session_flag, "--codec");
            }
            "--audio" => {
                session.audio = parse_audio(&next_value(&mut args, "--audio")?)?;
                mark_session_flag(&mut first_session_flag, "--audio");
            }
            "--passcode" => {
                session.passcode = Some(next_value(&mut args, "--passcode")?);
                mark_session_flag(&mut first_session_flag, "--passcode");
            }
            "--dump" => {
                session.dump_dir = Some(PathBuf::from(next_value(&mut args, "--dump")?));
                mark_session_flag(&mut first_session_flag, "--dump");
            }
            "--ack-mode" => {
                session.ack_mode = parse_ack_mode(&next_value(&mut args, "--ack-mode")?)?;
                mark_session_flag(&mut first_session_flag, "--ack-mode");
            }
            "--decoder" => {
                session.decoder = parse_decoder(&next_value(&mut args, "--decoder")?)?;
                mark_session_flag(&mut first_session_flag, "--decoder");
            }
            "--video-decoder" => {
                session.video_decoder =
                    parse_video_decoder(&next_value(&mut args, "--video-decoder")?)?;
                mark_session_flag(&mut first_session_flag, "--video-decoder");
            }
            "--audio-output" => {
                session.audio_output =
                    parse_audio_output(&next_value(&mut args, "--audio-output")?)?;
                mark_session_flag(&mut first_session_flag, "--audio-output");
            }
            "--video-sink" => {
                session.video_sink = parse_video_sink(&next_value(&mut args, "--video-sink")?)?;
                mark_session_flag(&mut first_session_flag, "--video-sink");
            }
            "--shm-name" => {
                session.shm_name = parse_shm_name(&next_value(&mut args, "--shm-name")?)?;
                mark_session_flag(&mut first_session_flag, "--shm-name");
            }
            "--queue-bytes" => {
                session.queue_bytes =
                    parse_usize(&next_value(&mut args, "--queue-bytes")?, "--queue-bytes")?;
                mark_session_flag(&mut first_session_flag, "--queue-bytes");
            }
            "--read-timeout-ms" => {
                session.read_timeout_ms = parse_u64(
                    &next_value(&mut args, "--read-timeout-ms")?,
                    "--read-timeout-ms",
                )?;
                mark_session_flag(&mut first_session_flag, "--read-timeout-ms");
            }
            "--connect-timeout-ms" => {
                session.connect_timeout_ms = parse_u64(
                    &next_value(&mut args, "--connect-timeout-ms")?,
                    "--connect-timeout-ms",
                )?;
                mark_session_flag(&mut first_session_flag, "--connect-timeout-ms");
            }
            "--write-timeout-ms" => {
                session.write_timeout_ms = parse_u64(
                    &next_value(&mut args, "--write-timeout-ms")?,
                    "--write-timeout-ms",
                )?;
                mark_session_flag(&mut first_session_flag, "--write-timeout-ms");
            }
            "--idle-timeout-ms" => {
                session.idle_timeout_ms = parse_u64(
                    &next_value(&mut args, "--idle-timeout-ms")?,
                    "--idle-timeout-ms",
                )?;
                mark_session_flag(&mut first_session_flag, "--idle-timeout-ms");
            }
            "--stdin-control" => {
                session.stdin_control = true;
                mark_session_flag(&mut first_session_flag, "--stdin-control");
            }
            "--profile-latency" => {
                session.profile_latency = true;
                mark_session_flag(&mut first_session_flag, "--profile-latency");
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    if discover_seconds.is_some() && seconds_alias.is_some() {
        return Err(
            "--seconds and --discover-seconds cannot be combined; use --discover-seconds <N>"
                .to_owned(),
        );
    }
    if !sources.any_enabled() {
        return Err("--no-adb, --no-udp and --no-dns-sd disable every discovery source".to_owned());
    }
    if adb_path.is_some() && !sources.adb {
        return Err("--adb-path cannot be combined with --no-adb".to_owned());
    }

    let Some(connect_uid) = connect_uid else {
        if let Some(flag) = first_session_flag {
            return Err(format!("{flag} requires --connect-uid in discover mode"));
        }
        let discover_seconds = discover_seconds.or(seconds_alias).unwrap_or(5);
        return Ok(Some(DiscoverConfig {
            discover_seconds,
            sources,
            adb_path,
            connect_uid: None,
            session: None,
        }));
    };

    if seconds_alias.is_some() {
        return Err(
            "--seconds is ambiguous with --connect-uid; use --discover-seconds <N> for the discovery timeout and --run-seconds <N> for the session duration"
                .to_owned(),
        );
    }
    validate_session_options(&session, width_set, height_set)?;
    let discover_seconds = discover_seconds.unwrap_or(5);
    Ok(Some(DiscoverConfig {
        discover_seconds,
        sources,
        adb_path,
        connect_uid: Some(connect_uid),
        session: Some(session),
    }))
}

fn mark_session_flag(slot: &mut Option<&'static str>, flag: &'static str) {
    if slot.is_none() {
        *slot = Some(flag);
    }
}

fn validate_session_options(
    cfg: &HostConfig,
    width_set: bool,
    height_set: bool,
) -> Result<(), String> {
    if width_set != height_set {
        return Err("--width and --height must be provided together".to_owned());
    }
    if let Some(w) = cfg.width {
        if w == 0 {
            return Err("--width must be greater than 0".to_owned());
        }
    }
    if let Some(h) = cfg.height {
        if h == 0 {
            return Err("--height must be greater than 0".to_owned());
        }
    }
    if let Some(fps) = cfg.fps {
        if !fps.is_finite() || fps < 1.0 {
            return Err("--fps must be finite and >= 1".to_owned());
        }
    }
    if !matches!(cfg.codec_raw, 1 | 2) {
        return Err("--codec must be 1 (H.264) or 2 (HEVC)".to_owned());
    }
    if cfg.queue_bytes == 0 {
        return Err("--queue-bytes must be greater than 0".to_owned());
    }
    if cfg.read_timeout_ms == 0 || cfg.connect_timeout_ms == 0 || cfg.write_timeout_ms == 0 {
        return Err("timeouts must be greater than 0 ms".to_owned());
    }
    validate_shm_name(&cfg.shm_name)?;
    Ok(())
}

fn parse_audio_output(s: &str) -> Result<AudioOutputMode, String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Err("--audio-output must not be empty".to_owned());
    }
    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        "none" => Ok(AudioOutputMode::None),
        "default" => Ok(AudioOutputMode::Default),
        _ => Ok(AudioOutputMode::Device(trimmed.to_owned())),
    }
}

fn parse_video_sink(s: &str) -> Result<VideoSinkMode, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "none" => Ok(VideoSinkMode::None),
        "shm" => Ok(VideoSinkMode::Shm),
        _ => Err(format!("--video-sink expects none or shm, got {s}")),
    }
}

fn validate_shm_name(name: &str) -> Result<(), String> {
    phone_as_webcam_sinks::validate_shm_name(name).map_err(|error| format!("--shm-name: {error}"))
}

fn parse_shm_name(s: &str) -> Result<String, String> {
    validate_shm_name(s)?;
    Ok(s.to_owned())
}

fn next_value<I>(args: &mut std::iter::Peekable<I>, flag: &str) -> Result<String, String>
where
    I: Iterator<Item = String>,
{
    args.next()
        .ok_or_else(|| format!("{flag} requires a value"))
}

fn parse_u32(s: &str, flag: &str) -> Result<u32, String> {
    s.parse::<u32>()
        .map_err(|_| format!("{flag}: invalid integer: {s}"))
}

fn parse_u64(s: &str, flag: &str) -> Result<u64, String> {
    s.parse::<u64>()
        .map_err(|_| format!("{flag}: invalid integer: {s}"))
}

fn parse_usize(s: &str, flag: &str) -> Result<usize, String> {
    s.parse::<usize>()
        .map_err(|_| format!("{flag}: invalid integer: {s}"))
}

fn parse_fps(s: &str) -> Result<f32, String> {
    s.parse::<f32>()
        .map_err(|_| format!("--fps: invalid number: {s}"))
}

fn parse_codec(s: &str) -> Result<u32, String> {
    s.parse::<u32>()
        .map_err(|_| format!("--codec: invalid number: {s}"))
}

fn parse_audio(s: &str) -> Result<bool, String> {
    match s {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => Err(format!("--audio expects 0 or 1, got {s}")),
    }
}

fn parse_seconds(s: &str, flag: &str) -> Result<Option<u64>, String> {
    let value: u64 = s
        .parse()
        .map_err(|_| format!("{flag}: invalid integer: {s}"))?;
    Ok(if value == 0 { None } else { Some(value) })
}

fn parse_positive_seconds(s: &str, flag: &str) -> Result<u64, String> {
    let value: u64 = s
        .parse()
        .map_err(|_| format!("{flag}: invalid integer: {s}"))?;
    if value == 0 {
        return Err(format!("{flag} must be greater than 0"));
    }
    Ok(value)
}

fn parse_ack_mode(s: &str) -> Result<AckMode, String> {
    match s {
        "decode-start" => Ok(AckMode::DecodeStart),
        "receive" => Ok(AckMode::Receive),
        _ => Err(format!(
            "--ack-mode expects decode-start or receive, got {s}"
        )),
    }
}

fn parse_decoder(s: &str) -> Result<DecoderKind, String> {
    match s {
        "native" => Ok(DecoderKind::Native),
        "null" => Ok(DecoderKind::Null),
        _ => Err(format!("--decoder expects native or null, got {s}")),
    }
}

fn parse_video_decoder(s: &str) -> Result<VideoDecodeMode, String> {
    s.parse::<VideoDecodeMode>()
        .map_err(|error| format!("--video-decoder: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(items: &[&str]) -> Result<Option<HostConfig>, String> {
        parse_args(items.iter().map(|s| (*s).to_owned()))
    }

    fn parse_cli_items(items: &[&str]) -> Result<CliCommand, String> {
        parse_cli(items.iter().map(|s| (*s).to_owned()))
    }

    fn parse_discover(items: &[&str]) -> Result<DiscoverConfig, String> {
        match parse_cli_items(items)? {
            CliCommand::Discover(cfg) => Ok(cfg),
            other => Err(format!("expected discover command, got {other:?}")),
        }
    }

    #[test]
    fn help_returns_none() {
        assert_eq!(parse(&["--help"]).unwrap(), None);
        assert_eq!(parse(&["-h"]).unwrap(), None);
        assert_eq!(parse_cli_items(&["--help"]).unwrap(), CliCommand::Help);
        assert_eq!(
            parse_cli_items(&["discover", "--help"]).unwrap(),
            CliCommand::Help
        );
        assert_eq!(
            parse_cli_items(&["discover", "-h"]).unwrap(),
            CliCommand::Help
        );
    }

    #[test]
    fn minimal_config_defaults() {
        let cfg = parse(&["--connect", "192.0.2.1:4699"]).unwrap().unwrap();
        assert_eq!(cfg.connect, "192.0.2.1:4699");
        assert_eq!(cfg.codec_raw, 1);
        assert!(cfg.audio);
        assert_eq!(cfg.seconds, Some(10));
        assert_eq!(cfg.ack_mode, AckMode::DecodeStart);
        assert_eq!(cfg.decoder, DecoderKind::Native);
        assert_eq!(cfg.video_decoder, VideoDecodeMode::Auto);
        assert_eq!(cfg.audio_output, AudioOutputMode::Default);
        assert_eq!(cfg.video_sink, VideoSinkMode::Shm);
        assert_eq!(cfg.shm_name, DEFAULT_SHM_NAME);
        assert_eq!(cfg.queue_bytes, 7_000_064);
    }

    #[test]
    fn full_config_parses() {
        let cfg = parse(&[
            "--connect",
            "[::1]:4699",
            "--width",
            "1920",
            "--height",
            "1080",
            "--fps",
            "30",
            "--codec",
            "2",
            "--audio",
            "0",
            "--passcode",
            "pw",
            "--seconds",
            "0",
            "--dump",
            "out",
            "--ack-mode",
            "receive",
            "--decoder",
            "null",
            "--video-decoder",
            "hardware",
            "--audio-output",
            "VB-Audio",
            "--video-sink",
            "none",
            "--shm-name",
            "custom_frame_map",
            "--queue-bytes",
            "12345",
            "--read-timeout-ms",
            "100",
            "--connect-timeout-ms",
            "200",
            "--write-timeout-ms",
            "300",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(cfg.connect, "[::1]:4699");
        assert_eq!(cfg.width, Some(1920));
        assert_eq!(cfg.height, Some(1080));
        assert_eq!(cfg.fps, Some(30.0));
        assert_eq!(cfg.codec_raw, 2);
        assert!(!cfg.audio);
        assert_eq!(cfg.passcode.as_deref(), Some("pw"));
        assert_eq!(cfg.seconds, None);
        assert_eq!(cfg.dump_dir, Some(PathBuf::from("out")));
        assert_eq!(cfg.ack_mode, AckMode::Receive);
        assert_eq!(cfg.decoder, DecoderKind::Null);
        assert_eq!(cfg.video_decoder, VideoDecodeMode::Hardware);
        assert_eq!(
            cfg.audio_output,
            AudioOutputMode::Device("VB-Audio".to_owned())
        );
        assert_eq!(cfg.video_sink, VideoSinkMode::None);
        assert_eq!(cfg.shm_name, "custom_frame_map");
        assert_eq!(cfg.queue_bytes, 12345);
        assert_eq!(cfg.read_timeout_ms, 100);
        assert_eq!(cfg.connect_timeout_ms, 200);
        assert_eq!(cfg.write_timeout_ms, 300);
    }

    #[test]
    fn rejects_bad_arguments() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["--bogus"]).is_err());
        assert!(parse(&["--connect", "x:1", "--codec", "0"]).is_err());
        assert!(parse(&["--connect", "x:1", "--audio", "2"]).is_err());
        assert!(parse(&["--connect", "x:1", "--seconds", "-1"]).is_err());
        assert!(parse(&["--connect", "x:1", "--width", "640"]).is_err());
        assert!(parse(&["--connect", "x:1", "--width", "0", "--height", "480"]).is_err());
        assert!(parse(&["--connect", "x:1", "--fps", "nan"]).is_err());
        assert!(parse(&["--connect", "x:1", "--fps", "0"]).is_err());
        assert!(parse(&["--connect", "x:1", "--fps", "0.5"]).is_err());
        assert!(parse(&["--connect", "x:1", "--queue-bytes", "0"]).is_err());
        assert!(parse(&["--connect", "x:1", "--read-timeout-ms", "0"]).is_err());
        assert!(parse(&["--connect", "x:1", "--ack-mode", "late"]).is_err());
        assert!(parse(&["--connect", "x:1", "--decoder", "bogus"]).is_err());
        assert!(parse(&["--connect", "x:1", "--video-decoder", "bogus"]).is_err());
        let cfg = parse(&["--connect", "x:1", "--video-decoder", "HW"])
            .unwrap()
            .unwrap();
        assert_eq!(cfg.video_decoder, VideoDecodeMode::Hardware);
        assert!(parse(&["--connect", "x:1", "--audio-output", "  "]).is_err());
        assert!(parse(&["--connect", "x:1", "--video-sink", "bogus"]).is_err());
        assert!(parse(&["--connect", "x:1", "--shm-name", "bad/name"]).is_err());
        assert!(parse(&["--connect", "x:1", "--shm-name", ""]).is_err());
        assert!(parse(&["--connect", "x:1", "--shm-name", "."]).is_err());
        assert!(parse(&["--connect", "x:1", "--shm-name", ".."]).is_err());
        assert!(parse(&["--connect", "x:1", "--shm-name", "trailing."]).is_err());
        assert!(parse(&["--connect"]).is_err());
        assert!(parse_cli_items(&["discover", "--bogus"]).is_err());
        assert!(parse_cli_items(&["discover", "--connect", "x:1"]).is_err());
        assert!(parse_cli_items(&["discover", "--help", "--bogus"]).is_ok());
    }

    #[test]
    fn cli_dispatch_selects_direct_and_discover_modes() {
        let direct = parse_cli_items(&["--connect", "192.0.2.1:4699"]).unwrap();
        match direct {
            CliCommand::Direct(cfg) => {
                assert_eq!(cfg.connect, "192.0.2.1:4699");
                assert_eq!(cfg.seconds, Some(10));
            }
            other => panic!("expected Direct, got {other:?}"),
        }
        assert_eq!(
            parse_cli_items(&["audio-devices"]).unwrap(),
            CliCommand::ListAudioDevices
        );
        assert_eq!(
            parse_cli_items(&["audio-devices", "--help"]).unwrap(),
            CliCommand::Help
        );
        assert!(parse_cli_items(&["audio-devices", "--extra"]).is_err());
        // Sink modes are ASCII case-insensitive.
        let cfg = parse(&["--connect", "x:1", "--video-sink", "NONE"])
            .unwrap()
            .unwrap();
        assert_eq!(cfg.video_sink, VideoSinkMode::None);
        let cfg = parse(&["--connect", "x:1", "--audio-output", "DEFAULT"])
            .unwrap()
            .unwrap();
        assert_eq!(cfg.audio_output, AudioOutputMode::Default);
        // No arguments keep the direct-mode missing --connect error.
        assert!(parse_cli_items(&[]).is_err());
    }

    #[test]
    fn discover_defaults_and_timeout_aliases() {
        let cfg = parse_discover(&["discover"]).unwrap();
        assert_eq!(cfg.discover_seconds, 5);
        assert_eq!(cfg.sources, DiscoverSources::ALL);
        assert_eq!(cfg.adb_path, None);
        assert_eq!(cfg.connect_uid, None);
        assert_eq!(cfg.session, None);

        let cfg = parse_discover(&["discover", "--seconds", "3"]).unwrap();
        assert_eq!(cfg.discover_seconds, 3);

        let cfg = parse_discover(&["discover", "--discover-seconds", "7"]).unwrap();
        assert_eq!(cfg.discover_seconds, 7);

        assert!(parse_discover(&["discover", "--discover-seconds", "0"]).is_err());
        assert!(parse_discover(&["discover", "--seconds", "0"]).is_err());
        assert!(parse_discover(&["discover", "--discover-seconds", "x"]).is_err());
        assert!(parse_discover(&["discover", "--seconds"]).is_err());
        assert!(
            parse_discover(&["discover", "--seconds", "1", "--discover-seconds", "2"]).is_err()
        );
        assert!(parse_discover(&["discover", "--seconds", "2", "--seconds", "3"]).is_err());
        assert!(parse_discover(&[
            "discover",
            "--discover-seconds",
            "2",
            "--discover-seconds",
            "3"
        ])
        .is_err());
    }

    #[test]
    fn discover_validates_sources_adb_path_and_session_flags() {
        let cfg = parse_discover(&[
            "discover",
            "--discover-seconds",
            "9",
            "--no-udp",
            "--no-dns-sd",
            "--adb-path",
            "C:/tools/adb.exe",
        ])
        .unwrap();
        assert_eq!(cfg.discover_seconds, 9);
        assert_eq!(
            cfg.sources,
            DiscoverSources {
                adb: true,
                udp: false,
                dns_sd: false
            }
        );
        assert_eq!(cfg.adb_path, Some(PathBuf::from("C:/tools/adb.exe")));

        assert!(parse_discover(&["discover", "--no-udp", "--no-dns-sd", "--no-adb"]).is_err());
        assert!(parse_discover(&["discover", "--no-adb", "--adb-path", "adb"]).is_err());
        assert!(parse_discover(&["discover", "--adb-path", "  "]).is_err());
        assert!(parse_discover(&["discover", "--run-seconds", "5"]).is_err());
        assert!(parse_discover(&["discover", "--width", "640", "--height", "480"]).is_err());
        assert!(parse_discover(&["discover", "--codec", "2"]).is_err());
        assert!(parse_discover(&["discover", "--ack-mode", "receive"]).is_err());
        assert!(parse_discover(&["discover", "--video-decoder", "auto"]).is_err());
        assert!(parse_discover(&["discover", "--audio-output", "none"]).is_err());
        assert!(parse_discover(&["discover", "--video-sink", "shm"]).is_err());
        assert!(parse_discover(&["discover", "--shm-name", "map1"]).is_err());
        assert!(parse_discover(&["discover", "--connect-uid", "abc"]).is_err());
        assert!(parse_discover(&["discover", "--connect-uid", &"G".repeat(32)]).is_err());
    }

    #[test]
    fn discover_connect_uid_parses_session_options_and_rejects_ambiguous_seconds() {
        let uid_hex = "00112233445566778899aabbccddeeff";
        let canonical = uid_hex.to_ascii_uppercase();
        let cfg = parse_discover(&[
            "discover",
            "--discover-seconds",
            "8",
            "--adb-path",
            "adb",
            "--connect-uid",
            uid_hex,
            "--run-seconds",
            "0",
            "--width",
            "1280",
            "--height",
            "720",
            "--fps",
            "30",
            "--codec",
            "2",
            "--audio",
            "0",
            "--passcode",
            "secret",
            "--dump",
            "out",
            "--ack-mode",
            "receive",
            "--video-decoder",
            "software",
            "--audio-output",
            "none",
            "--video-sink",
            "shm",
            "--shm-name",
            "session_map",
            "--queue-bytes",
            "4096",
            "--read-timeout-ms",
            "100",
            "--connect-timeout-ms",
            "200",
            "--write-timeout-ms",
            "300",
        ])
        .unwrap();
        assert_eq!(cfg.discover_seconds, 8);
        assert_eq!(cfg.adb_path, Some(PathBuf::from("adb")));
        assert_eq!(cfg.connect_uid, Some(Uid::from_hex(&canonical).unwrap()));
        let session = cfg.session.expect("session config");
        assert_eq!(session.connect, "");
        assert_eq!(session.seconds, None);
        assert_eq!(session.width, Some(1280));
        assert_eq!(session.height, Some(720));
        assert_eq!(session.fps, Some(30.0));
        assert_eq!(session.codec_raw, 2);
        assert!(!session.audio);
        assert_eq!(session.passcode.as_deref(), Some("secret"));
        assert_eq!(session.dump_dir, Some(PathBuf::from("out")));
        assert_eq!(session.ack_mode, AckMode::Receive);
        assert_eq!(session.video_decoder, VideoDecodeMode::Software);
        assert_eq!(session.audio_output, AudioOutputMode::None);
        assert_eq!(session.video_sink, VideoSinkMode::Shm);
        assert_eq!(session.shm_name, "session_map");
        assert_eq!(session.queue_bytes, 4096);
        assert_eq!(session.read_timeout_ms, 100);
        assert_eq!(session.connect_timeout_ms, 200);
        assert_eq!(session.write_timeout_ms, 300);

        let cfg =
            parse_discover(&["discover", "--connect-uid", uid_hex, "--run-seconds", "25"]).unwrap();
        assert_eq!(cfg.discover_seconds, 5);
        let session = cfg.session.expect("session config");
        assert_eq!(session.seconds, Some(25));
        assert_eq!(session.codec_raw, 1);
        assert!(session.audio);

        // --seconds is rejected with --connect-uid; the explicit flags are required.
        let err =
            parse_discover(&["discover", "--connect-uid", uid_hex, "--seconds", "3"]).unwrap_err();
        assert!(err.contains("ambiguous"), "{err}");
        let err = parse_discover(&[
            "discover",
            "--connect-uid",
            uid_hex,
            "--run-seconds",
            "3",
            "--discover-seconds",
            "1",
            "--width",
            "640",
        ])
        .unwrap_err();
        assert!(err.contains("--width and --height"), "{err}");
        assert!(parse_discover(&["discover", "--connect-uid", uid_hex, "--codec", "0"]).is_err());
        assert!(parse_discover(&["discover", "--connect-uid", uid_hex, "--codec", "2"]).is_ok());
    }

    #[test]
    fn discover_decoder_flag_requires_connect_uid_and_parses() {
        let uid_hex = "00112233445566778899aabbccddeeff";
        let err = parse_discover(&["discover", "--decoder", "native"]).unwrap_err();
        assert!(err.contains("--connect-uid"), "{err}");
        assert!(
            parse_discover(&["discover", "--connect-uid", uid_hex, "--decoder", "bogus"]).is_err()
        );
        let cfg = parse_discover(&["discover", "--connect-uid", uid_hex]).unwrap();
        assert_eq!(cfg.session.unwrap().decoder, DecoderKind::Native);
        let cfg =
            parse_discover(&["discover", "--connect-uid", uid_hex, "--decoder", "null"]).unwrap();
        assert_eq!(cfg.session.unwrap().decoder, DecoderKind::Null);
    }

    #[test]
    fn stdin_control_and_idle_timeout_flags_parse() {
        let cfg = parse(&["--connect", "127.0.0.1:4699", "--stdin-control"])
            .unwrap()
            .unwrap();
        assert!(cfg.stdin_control);
        assert!(
            !parse(&["--connect", "127.0.0.1:4699"])
                .unwrap()
                .unwrap()
                .stdin_control
        );

        let cfg = parse(&["--connect", "127.0.0.1:4699", "--idle-timeout-ms", "0"])
            .unwrap()
            .unwrap();
        assert_eq!(cfg.idle_timeout_ms, 0);
        let cfg = parse(&["--connect", "127.0.0.1:4699", "--idle-timeout-ms", "1234"])
            .unwrap()
            .unwrap();
        assert_eq!(cfg.idle_timeout_ms, 1234);
        assert!(parse(&["--connect", "127.0.0.1:4699", "--idle-timeout-ms", "x"]).is_err());

        let uid_hex = "00112233445566778899aabbccddeeff";
        let cfg = parse_discover(&[
            "discover",
            "--connect-uid",
            uid_hex,
            "--stdin-control",
            "--idle-timeout-ms",
            "5000",
        ])
        .unwrap();
        let session = cfg.session.unwrap();
        assert!(session.stdin_control);
        assert_eq!(session.idle_timeout_ms, 5000);
    }

    #[test]
    fn profile_latency_flag_parses_and_discover_requires_connect_uid() {
        assert!(!HostConfig::default().profile_latency);
        let cfg = parse(&["--connect", "192.0.2.1:4699"]).unwrap().unwrap();
        assert!(!cfg.profile_latency);
        assert!(HELP.contains("--profile-latency"));

        let cfg = parse(&["--connect", "192.0.2.1:4699", "--profile-latency"])
            .unwrap()
            .unwrap();
        assert!(cfg.profile_latency);
        let cfg = parse(&[
            "--connect",
            "192.0.2.1:4699",
            "--profile-latency",
            "--profile-latency",
        ])
        .unwrap()
        .unwrap();
        assert!(cfg.profile_latency);

        let uid_hex = "00112233445566778899aabbccddeeff";
        let err = parse_discover(&["discover", "--profile-latency"]).unwrap_err();
        assert!(err.contains("--connect-uid"), "{err}");
        assert!(err.contains("--profile-latency"), "{err}");

        let cfg =
            parse_discover(&["discover", "--connect-uid", uid_hex, "--profile-latency"]).unwrap();
        assert!(cfg.session.expect("session config").profile_latency);

        let cfg = parse_discover(&["discover", "--connect-uid", uid_hex]).unwrap();
        assert!(!cfg.session.expect("session config").profile_latency);
    }

    #[test]
    fn doctor_command_parses_flags_and_help() {
        assert!(HELP.contains("doctor"));
        assert!(HELP.contains("--fix"));
        assert!(HELP.contains("--json"));
        assert_eq!(
            parse_cli(["doctor".to_owned()]).unwrap(),
            CliCommand::Doctor(DoctorOptions::default())
        );
        assert_eq!(
            parse_cli(["doctor".to_owned(), "--fix".to_owned(), "--json".to_owned()]).unwrap(),
            CliCommand::Doctor(DoctorOptions {
                fix: true,
                json: true,
            })
        );
        assert_eq!(
            parse_cli(["doctor".to_owned(), "--help".to_owned()]).unwrap(),
            CliCommand::Help
        );
        let err = parse_cli(["doctor".to_owned(), "--bogus".to_owned()]).unwrap_err();
        assert!(err.contains("unexpected argument after 'doctor'"));
        assert!(parse_cli(["doctor".to_owned(), "extra".to_owned()]).is_err());
    }
}
