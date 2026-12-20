//! Hand-rolled command-line parser and help text (no external dependencies).

use std::path::PathBuf;

use phone_as_webcam_proto::{
    Codec,
    FormatEntry,
};

/// Default TCP port of the phone info server (`block`).
pub const BLOCK_PORT: u16 = 4697;
/// Default TCP port of the phone session server (`session`).
pub const SESSION_PORT: u16 = 4699;
/// Default `block` read timeout in milliseconds.
pub const DEFAULT_TIMEOUT_MS: u64 = 2000;
/// Default `session` capture duration in seconds.
pub const DEFAULT_SECONDS: u64 = 5;
/// Default `session` capture cap in raw bytes (50 MiB).
pub const DEFAULT_MAX_BYTES: u64 = 50 * 1024 * 1024;
/// Upper bound for `--ack-delay-ms`.
pub const MAX_ACK_DELAY_MS: u64 = 60_000;

/// Parsed top-level command.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Print help and exit successfully.
    Help,
    /// Read one raw 0x118-byte device block from TCP 4697.
    Block(BlockArgs),
    /// Capture a framed session stream from TCP 4699.
    Session(SessionArgs),
}

/// Arguments for `wire-probe block`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockArgs {
    /// Phone IP address or hostname.
    pub host: String,
    /// TCP port (default 4697).
    pub port: u16,
    /// Optional capture directory for `device_block_4697.bin`.
    pub out: Option<PathBuf>,
    /// Overall read timeout in milliseconds.
    pub timeout_ms: u64,
}

/// `0x09` timing-ack policy for `wire-probe session`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AckMode {
    /// Send `0x09` immediately on each `0x08` (the default).
    Receive,
    /// Do not send any `0x09` (`--no-ack`).
    Off,
}

impl AckMode {
    /// Short label used in logs and summaries.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Receive => "receive",
            Self::Off => "off",
        }
    }
}

/// Arguments for `wire-probe session`.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionArgs {
    /// Phone IP address or hostname.
    pub host: String,
    /// TCP port (default 4699).
    pub port: u16,
    /// Optional capture directory.
    pub out: Option<PathBuf>,
    /// Capture duration from connect, in seconds.
    pub seconds: u64,
    /// Codec for `0x0b` (1 = H.264, 2 = HEVC).
    pub codec: Codec,
    /// Explicit `0x0b` format override; `None` auto-picks from `0x0a`.
    pub explicit_format: Option<FormatEntry>,
    /// `0x0b` audio enable flag.
    pub audio_enable: bool,
    /// Passcode used to answer a `0x17` challenge.
    pub passcode: Option<String>,
    /// `0x09` ack policy.
    pub ack_mode: AckMode,
    /// Delay before each `0x09` ack, in milliseconds.
    pub ack_delay_ms: u64,
    /// Stop after this many raw bytes received.
    pub max_bytes: u64,
}

/// Full CLI help text printed by `wire-probe --help`.
pub const HELP: &str = "\
wire-probe - Phase 0 clean-room wire probe and fixture capture for compatible Android v2.9.7 peers

USAGE:
  wire-probe --help
  wire-probe block   --host <ip> [--port 4697] [--out <dir>] [--timeout-ms 2000]
  wire-probe session --host <ip> [--port 4699] [--out <dir>] [--seconds 5]
                     [--codec 1|2] [--width W --height H --fps F]
                     [--audio 1|0] [--passcode <string>]
                     [--no-ack | --ack-receive] [--ack-delay-ms N]
                     [--max-bytes N]

COMMANDS:
  block
      Connect to the phone info server (TCP 4697 by default) and read one raw
      0x118-byte device block within --timeout-ms (the budget covers TCP
      connect plus the block read). The block is validated and
      decoded with phone-as-webcam-proto and the probe prints type/len, UID hex,
      category, constant and name. With --out, the exact 0x118-byte block is
      saved as device_block_4697.bin. A truncated, timed-out or invalid block
      exits nonzero with a clear error.

  session
      Connect to the phone session server (TCP 4699 by default) and capture
      the framed phone->PC stream until --seconds elapse, the peer closes the
      connection, --max-bytes are received, or an impossible handshake aborts.
      Every complete frame is decoded and summarized through phone-as-webcam-proto
      typed codecs (0x01, 0x07, 0x08, 0x0a, 0x10, 0x13-0x19, 0x17, 0x18,
      legacy types and unknown types). Malformed framing exits nonzero.

SESSION OPTIONS:
  --host <ip>              Phone IP address or hostname (required).
  --port <port>            Phone session port (default 4699).
  --out <dir>              Create/use this capture directory and save:
                             stream_raw.bin   exact raw bytes received (RX)
                             NNN_type=0xTT_len=LEN.bin
                                              one file per complete RX frame
                                              (full wire bytes incl. header)
                             summary.txt      per-frame log plus final summary
  --seconds <N>            Capture duration from successful connect (default 5).
  --codec <1|2>            FormatSelect codec: 1 = H.264 (default), 2 = HEVC.
  --width <W> --height <H> --fps <F>
                           Explicit 0x0b format; all three must be given
                           together. Width/height must be nonzero and fps must
                           be finite and > 0. Without them the probe auto-picks
                           from the 0x0a list: prefer 1280x720@30, else
                           640x480@30, else the first usable entry.
  --audio <1|0>            FormatSelect audio_enable (default 1).
  --passcode <string>      Answer a 0x17 passcode challenge with
                           challenge ^ FNV1a64(passcode). If a challenge is
                           received without a usable --passcode, the probe
                           prints the challenge, sends no 0x17 reply, no 0x11
                           and no 0x0b, still captures the initial frames
                           (0x01/0x0a/0x18), and exits nonzero telling you to
                           pass --passcode.
  --no-ack                 Do not send any 0x09 timing acks.
  --ack-receive            Send 0x09 immediately on each 0x08 frame (default).
                           Each ack echoes that frame's pts_seconds and carries
                           `interval` = seconds since the previous 0x09 was
                           sent (0.0 on the first ack) and `render_duration` =
                           0.0. See --ack-delay-ms.
  --ack-delay-ms <N>       Sleep up to N ms before sending each 0x09 ack
                           (default 0, max 60000). The sleep is capped to the
                           remaining --seconds budget and no ack is sent once
                           the deadline has passed. Cannot be combined with
                           --no-ack.
  --max-bytes <N>          Stop after N raw bytes received from the phone
                           (default 52428800 = 50 MiB).

HANDSHAKE:
  Handshake frames are sent only after a 0x0a format list is received, and
  only once:
    1. 0x11 HostConstants {12, 17}   (always before 0x0b)
    2. 0x0b FormatSelect {audio_enable, codec, width, height, fps}
  The probe never sends 0x0c (diagnostic) or 0x1a (status indicator). A later
  0x0a is logged but does not trigger another 0x0b. If a 0x0a or 0x17 frame
  cannot be decoded, or the 0x0a list has zero entries, the probe prints an
  error, sends no 0x11/0x0b, captures initial frames and exits nonzero. A 0x17
  challenge is answered when a usable --passcode was given.

OUTPUT AND MEMORY:
  Reads use bounded 64 KiB chunks with phone-as-webcam-proto's FrameBuffer (frame
  length capped at 0x4c4b40). Capture files are written incrementally, so
  memory stays bounded. A partial trailing frame at stop is reported and
  ignored. Write timeout is 2 seconds.

EXAMPLES:
  wire-probe block --host 192.168.1.50 --out tools/fixtures/raw/phone1
  wire-probe session --host 192.168.1.50 --seconds 10 --out tools/fixtures/raw/phone1
  wire-probe session --host 192.168.1.50 --passcode 123456 --width 1280 --height 720 --fps 30
  wire-probe session --host 192.168.1.50 --codec 2 --audio 0 --no-ack --seconds 5
  wire-probe session --host 192.168.1.50 --ack-delay-ms 50 --seconds 10
  wire-probe block --host 127.0.0.1 --port 4697 --timeout-ms 5000

FIXTURE HYGIENE:
  Raw 0x01/0x18 frames contain the real UID, device name and camera names;
  0x08 carries real video and 0x07 real microphone audio; summary.txt also
  prints those names and the 0x17 challenge. Raw captures are for local
  analysis only: set a dummy device name/passcode and a test scene, keep
  captures out of git (tools/fixtures/raw/ is ignored), and sanitize before
  committing fixtures.

Exit status: 0 on success; 1 on probe/IO/protocol/handshake failure; 2 on
invalid command-line usage.";

/// Parse CLI arguments (without argv[0]).
///
/// # Errors
///
/// Returns a human-readable usage error string.
pub fn parse_args<I, S>(args: I) -> Result<Command, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let args: Vec<String> = args.into_iter().map(|a| a.as_ref().to_owned()).collect();
    let Some(first) = args.first() else {
        return Err("missing command (expected 'block' or 'session')".to_owned());
    };
    match first.as_str() {
        "--help" | "-h" | "help" => Ok(Command::Help),
        "block" => {
            parse_block(&args[1..]).map(|parsed| parsed.map_or(Command::Help, Command::Block))
        }
        "session" => {
            parse_session(&args[1..]).map(|parsed| parsed.map_or(Command::Help, Command::Session))
        }
        other => Err(format!(
            "unknown command '{other}' (expected 'block' or 'session')"
        )),
    }
}

struct ArgCursor<'a> {
    items: &'a [String],
    index: usize,
}

impl<'a> ArgCursor<'a> {
    fn new(items: &'a [String]) -> Self {
        Self { items, index: 0 }
    }

    fn next_flag(&mut self) -> Result<Option<(String, Option<String>)>, String> {
        let Some(raw) = self.items.get(self.index) else {
            return Ok(None);
        };
        self.index += 1;
        if raw == "-h" {
            return Ok(Some((raw.clone(), None)));
        }
        if !raw.starts_with("--") {
            return Err(format!(
                "unexpected argument '{raw}' (options start with --)"
            ));
        }
        match raw.split_once('=') {
            Some((flag, value)) => Ok(Some((flag.to_owned(), Some(value.to_owned())))),
            None => Ok(Some((raw.clone(), None))),
        }
    }

    fn value(&mut self, flag: &str, inline: Option<String>) -> Result<String, String> {
        if let Some(value) = inline {
            return Ok(value);
        }
        let Some(value) = self.items.get(self.index) else {
            return Err(format!("missing value for {flag}"));
        };
        if value.starts_with("--") {
            return Err(format!("missing value for {flag}"));
        }
        self.index += 1;
        Ok(value.clone())
    }
}

fn reject_value(flag: &str, inline: Option<&str>) -> Result<(), String> {
    if inline.is_some() {
        Err(format!("{flag} does not take a value"))
    } else {
        Ok(())
    }
}

fn parse_block(args: &[String]) -> Result<Option<BlockArgs>, String> {
    let mut host: Option<String> = None;
    let mut port = BLOCK_PORT;
    let mut out = None;
    let mut timeout_ms = DEFAULT_TIMEOUT_MS;
    let mut cursor = ArgCursor::new(args);
    while let Some((flag, inline)) = cursor.next_flag()? {
        match flag.as_str() {
            "--help" | "-h" => return Ok(None),
            "--host" => host = Some(cursor.value(&flag, inline)?),
            "--port" => port = parse_port(&cursor.value(&flag, inline)?)?,
            "--out" => out = Some(parse_out(&cursor.value(&flag, inline)?)?),
            "--timeout-ms" => {
                timeout_ms = parse_positive_u64(&cursor.value(&flag, inline)?, "--timeout-ms")?;
            }
            other => return Err(format!("unknown option '{other}' for 'block'")),
        }
    }
    let host = host.ok_or_else(|| "block requires --host <ip>".to_owned())?;
    validate_host(&host)?;
    Ok(Some(BlockArgs {
        host,
        port,
        out,
        timeout_ms,
    }))
}

fn parse_session(args: &[String]) -> Result<Option<SessionArgs>, String> {
    let mut host: Option<String> = None;
    let mut port = SESSION_PORT;
    let mut out = None;
    let mut seconds = DEFAULT_SECONDS;
    let mut codec = Codec::H264;
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    let mut fps: Option<f32> = None;
    let mut audio_enable = true;
    let mut passcode: Option<String> = None;
    let mut no_ack = false;
    let mut ack_receive = false;
    let mut ack_delay_ms: Option<u64> = None;
    let mut max_bytes = DEFAULT_MAX_BYTES;

    let mut cursor = ArgCursor::new(args);
    while let Some((flag, inline)) = cursor.next_flag()? {
        match flag.as_str() {
            "--help" | "-h" => return Ok(None),
            "--host" => host = Some(cursor.value(&flag, inline)?),
            "--port" => port = parse_port(&cursor.value(&flag, inline)?)?,
            "--out" => out = Some(parse_out(&cursor.value(&flag, inline)?)?),
            "--seconds" => {
                seconds = parse_positive_u64(&cursor.value(&flag, inline)?, "--seconds")?;
            }
            "--codec" => codec = parse_codec(&cursor.value(&flag, inline)?)?,
            "--width" => {
                width = Some(parse_positive_u32(
                    &cursor.value(&flag, inline)?,
                    "--width",
                )?);
            }
            "--height" => {
                height = Some(parse_positive_u32(
                    &cursor.value(&flag, inline)?,
                    "--height",
                )?);
            }
            "--fps" => fps = Some(parse_fps(&cursor.value(&flag, inline)?)?),
            "--audio" => audio_enable = parse_audio(&cursor.value(&flag, inline)?)?,
            "--passcode" => passcode = Some(cursor.value(&flag, inline)?),
            "--no-ack" => {
                reject_value(&flag, inline.as_deref())?;
                no_ack = true;
            }
            "--ack-receive" => {
                reject_value(&flag, inline.as_deref())?;
                ack_receive = true;
            }
            "--ack-delay-ms" => {
                ack_delay_ms = Some(parse_ack_delay(&cursor.value(&flag, inline)?)?);
            }
            "--max-bytes" => {
                max_bytes = parse_positive_u64(&cursor.value(&flag, inline)?, "--max-bytes")?;
            }
            other => return Err(format!("unknown option '{other}' for 'session'")),
        }
    }

    let host = host.ok_or_else(|| "session requires --host <ip>".to_owned())?;
    validate_host(&host)?;
    if no_ack && ack_receive {
        return Err("cannot combine --no-ack with --ack-receive".to_owned());
    }
    let ack_mode = if no_ack {
        AckMode::Off
    } else {
        AckMode::Receive
    };
    let ack_delay_ms = ack_delay_ms.unwrap_or(0);
    if ack_mode == AckMode::Off && ack_delay_ms > 0 {
        return Err("cannot combine --no-ack with a non-zero --ack-delay-ms".to_owned());
    }
    let explicit_format = match (width, height, fps) {
        (None, None, None) => None,
        (Some(width), Some(height), Some(fps)) => Some(FormatEntry::new(width, height, fps)),
        _ => {
            return Err(
                "--width, --height and --fps must be specified together (or all omitted)"
                    .to_owned(),
            );
        }
    };
    Ok(Some(SessionArgs {
        host,
        port,
        out,
        seconds,
        codec,
        explicit_format,
        audio_enable,
        passcode,
        ack_mode,
        ack_delay_ms,
        max_bytes,
    }))
}

fn validate_host(host: &str) -> Result<(), String> {
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return Err(
            "--host must be a non-empty IP address or hostname without whitespace".to_owned(),
        );
    }
    Ok(())
}

fn parse_port(value: &str) -> Result<u16, String> {
    match value.parse::<u16>() {
        Ok(port) if port > 0 => Ok(port),
        _ => Err(format!(
            "invalid value '{value}' for --port: expected an integer in 1..=65535"
        )),
    }
}

fn parse_out(value: &str) -> Result<PathBuf, String> {
    if value.is_empty() {
        return Err("--out requires a non-empty directory path".to_owned());
    }
    Ok(PathBuf::from(value))
}

fn parse_positive_u64(value: &str, flag: &str) -> Result<u64, String> {
    match value.parse::<u64>() {
        Ok(number) if number > 0 => Ok(number),
        _ => Err(format!(
            "invalid value '{value}' for {flag}: expected a positive integer"
        )),
    }
}

fn parse_ack_delay(value: &str) -> Result<u64, String> {
    let millis = parse_non_negative_u64(value, "--ack-delay-ms")?;
    if millis > MAX_ACK_DELAY_MS {
        Err(format!(
            "invalid value '{value}' for --ack-delay-ms: maximum is {MAX_ACK_DELAY_MS}"
        ))
    } else {
        Ok(millis)
    }
}

fn parse_non_negative_u64(value: &str, flag: &str) -> Result<u64, String> {
    value
        .parse::<u64>()
        .map_err(|_| format!("invalid value '{value}' for {flag}: expected a non-negative integer"))
}

fn parse_positive_u32(value: &str, flag: &str) -> Result<u32, String> {
    match value.parse::<u32>() {
        Ok(number) if number > 0 => Ok(number),
        _ => Err(format!(
            "invalid value '{value}' for {flag}: expected a positive integer"
        )),
    }
}

fn parse_fps(value: &str) -> Result<f32, String> {
    match value.parse::<f32>() {
        Ok(fps) if fps.is_finite() && fps > 0.0 => Ok(fps),
        _ => Err(format!(
            "invalid value '{value}' for --fps: expected a finite number greater than 0"
        )),
    }
}

fn parse_audio(value: &str) -> Result<bool, String> {
    match value {
        "1" => Ok(true),
        "0" => Ok(false),
        _ => Err(format!(
            "invalid value '{value}' for --audio: expected 1 or 0"
        )),
    }
}

fn parse_codec(value: &str) -> Result<Codec, String> {
    let raw = value.parse::<u32>().map_err(|_| codec_error(value))?;
    Codec::from_raw(raw).ok_or_else(|| codec_error(value))
}

fn codec_error(value: &str) -> String {
    format!("invalid value '{value}' for --codec: expected 1 (H.264) or 2 (HEVC)")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(args: &[&str]) -> BlockArgs {
        match parse_args(args) {
            Ok(Command::Block(args)) => args,
            other => panic!("expected block command, got {other:?}"),
        }
    }

    fn session(args: &[&str]) -> SessionArgs {
        match parse_args(args) {
            Ok(Command::Session(args)) => args,
            other => panic!("expected session command, got {other:?}"),
        }
    }

    #[test]
    fn help_variants() {
        assert_eq!(parse_args(["--help"]), Ok(Command::Help));
        assert_eq!(parse_args(["-h"]), Ok(Command::Help));
        assert_eq!(parse_args(["help"]), Ok(Command::Help));
        assert_eq!(parse_args(["session", "--help"]), Ok(Command::Help));
        assert_eq!(
            parse_args(["block", "--host", "1.2.3.4", "-h"]),
            Ok(Command::Help)
        );
        assert_eq!(
            parse_args(["session", "--host", "h", "--help"]),
            Ok(Command::Help)
        );
        assert!(parse_args(["bogus", "--help"]).is_err());

        // Help tokens in value position are ordinary values, not help requests.
        let passcode = session(&["session", "--host", "h", "--passcode", "-h"]);
        assert_eq!(passcode.passcode.as_deref(), Some("-h"));
        let help_ish = session(&["session", "--host", "h", "--passcode=--help"]);
        assert_eq!(help_ish.passcode.as_deref(), Some("--help"));

        assert!(HELP.contains("wire-probe session"));
        assert!(HELP.contains("--ack-receive"));
        assert!(HELP.contains("--no-ack"));
    }

    #[test]
    fn missing_or_unknown_command_errors() {
        assert!(parse_args(Vec::<&str>::new()).is_err());
        let err = parse_args(["bogus"]).unwrap_err();
        assert!(err.contains("unknown command 'bogus'"), "{err}");
    }

    #[test]
    fn block_defaults_and_options() {
        assert_eq!(
            block(&["block", "--host", "192.168.1.50"]),
            BlockArgs {
                host: "192.168.1.50".to_owned(),
                port: 4697,
                out: None,
                timeout_ms: 2000,
            }
        );
        assert_eq!(
            block(&[
                "block",
                "--host=10.0.0.5",
                "--port",
                "5000",
                "--out",
                "tools/fixtures/raw/p1",
                "--timeout-ms=750",
            ]),
            BlockArgs {
                host: "10.0.0.5".to_owned(),
                port: 5000,
                out: Some(PathBuf::from("tools/fixtures/raw/p1")),
                timeout_ms: 750,
            }
        );
    }

    #[test]
    fn block_rejects_bad_arguments() {
        for args in [
            vec!["block"],
            vec!["block", "--host"],
            vec!["block", "--host", "1.2.3.4", "--port", "0"],
            vec!["block", "--host", "1.2.3.4", "--port", "70000"],
            vec!["block", "--host", "1.2.3.4", "--port", "abc"],
            vec!["block", "--host", "1.2.3.4", "--timeout-ms", "0"],
            vec!["block", "--host", "1.2.3.4", "--out", ""],
            vec!["block", "--host", "1.2.3.4", "--bogus", "1"],
            vec!["block", "--host", "bad host"],
            vec!["block", "--host", "1.2.3.4", "extra"],
            vec!["block", "--host", "--port", "1"],
        ] {
            assert!(
                parse_args(args.clone()).is_err(),
                "expected error for {args:?}"
            );
        }
    }

    #[test]
    fn session_defaults() {
        let args = session(&["session", "--host", "192.168.1.50"]);
        assert_eq!(
            args,
            SessionArgs {
                host: "192.168.1.50".to_owned(),
                port: 4699,
                out: None,
                seconds: 5,
                codec: Codec::H264,
                explicit_format: None,
                audio_enable: true,
                passcode: None,
                ack_mode: AckMode::Receive,
                ack_delay_ms: 0,
                max_bytes: DEFAULT_MAX_BYTES,
            }
        );
    }

    #[test]
    fn session_all_options() {
        let args = session(&[
            "session",
            "--host",
            "192.168.1.60",
            "--port",
            "5001",
            "--out",
            "capture/dir",
            "--seconds",
            "12",
            "--codec",
            "2",
            "--width",
            "1920",
            "--height",
            "1080",
            "--fps",
            "29.97",
            "--audio",
            "0",
            "--passcode",
            "s3cret",
            "--no-ack",
            "--max-bytes",
            "12345",
        ]);
        assert_eq!(args.host, "192.168.1.60");
        assert_eq!(args.port, 5001);
        assert_eq!(args.out, Some(PathBuf::from("capture/dir")));
        assert_eq!(args.seconds, 12);
        assert_eq!(args.codec, Codec::Hevc);
        assert_eq!(
            args.explicit_format,
            Some(FormatEntry::new(1920, 1080, 29.97))
        );
        assert!(!args.audio_enable);
        assert_eq!(args.passcode.as_deref(), Some("s3cret"));
        assert_eq!(args.ack_mode, AckMode::Off);
        assert_eq!(args.ack_delay_ms, 0);
        assert_eq!(args.max_bytes, 12345);
    }

    #[test]
    fn session_ack_flags() {
        let receive = session(&["session", "--host", "h", "--ack-receive"]);
        assert_eq!(receive.ack_mode, AckMode::Receive);

        let delayed = session(&["session", "--host", "h", "--ack-delay-ms", "50"]);
        assert_eq!(delayed.ack_mode, AckMode::Receive);
        assert_eq!(delayed.ack_delay_ms, 50);

        let zero_delay = session(&["session", "--host", "h", "--ack-delay-ms", "0"]);
        assert_eq!(zero_delay.ack_delay_ms, 0);

        assert!(parse_args(["session", "--host", "h", "--no-ack", "--ack-receive"]).is_err());
        assert!(parse_args(["session", "--host", "h", "--no-ack", "--ack-delay-ms", "5"]).is_err());
        assert!(parse_args(["session", "--host", "h", "--ack-delay-ms", "-1"]).is_err());
        assert!(parse_args(["session", "--host", "h", "--ack-delay-ms", "60001"]).is_err());
        assert!(parse_args(["session", "--host", "h", "--no-ack=1"]).is_err());
        assert!(parse_args(["session", "--host", "h", "--ack-receive=1"]).is_err());

        let no_ack = session(&["session", "--host", "h", "--no-ack", "--ack-delay-ms=0"]);
        assert_eq!(no_ack.ack_mode, AckMode::Off);
    }

    #[test]
    fn session_rejects_bad_arguments() {
        for args in [
            vec!["session"],
            vec!["session", "--host", "h", "--codec", "0"],
            vec!["session", "--host", "h", "--codec", "3"],
            vec!["session", "--host", "h", "--codec", "h264"],
            vec!["session", "--host", "h", "--audio", "2"],
            vec!["session", "--host", "h", "--audio", "true"],
            vec!["session", "--host", "h", "--width", "1280"],
            vec![
                "session", "--host", "h", "--width", "1280", "--height", "720",
            ],
            vec![
                "session", "--host", "h", "--width", "0", "--height", "720", "--fps", "30",
            ],
            vec![
                "session", "--host", "h", "--width", "1280", "--height", "720", "--fps", "0",
            ],
            vec![
                "session", "--host", "h", "--width", "1280", "--height", "720", "--fps", "-30",
            ],
            vec![
                "session", "--host", "h", "--width", "1280", "--height", "720", "--fps", "NaN",
            ],
            vec![
                "session", "--host", "h", "--width", "1280", "--height", "720", "--fps", "inf",
            ],
            vec!["session", "--host", "h", "--seconds", "0"],
            vec!["session", "--host", "h", "--max-bytes", "0"],
            vec!["session", "--host", "h", "--port", "0"],
            vec!["session", "--host", "h", "--unknown", "x"],
            vec!["session", "--host", "h", "positional"],
            vec!["session", "--host", "h", "--passcode", "--help"],
        ] {
            assert!(
                parse_args(args.clone()).is_err(),
                "expected error for {args:?}"
            );
        }
    }

    #[test]
    fn session_equals_and_combined_format() {
        let args = session(&[
            "session",
            "--host=10.0.0.9",
            "--seconds=7",
            "--width=1280",
            "--height=720",
            "--fps=30",
            "--audio=1",
            "--passcode=pw=with=equals",
        ]);
        assert_eq!(args.host, "10.0.0.9");
        assert_eq!(args.seconds, 7);
        assert_eq!(
            args.explicit_format,
            Some(FormatEntry::new(1280, 720, 30.0))
        );
        assert!(args.audio_enable);
        assert_eq!(args.passcode.as_deref(), Some("pw=with=equals"));
    }
}
