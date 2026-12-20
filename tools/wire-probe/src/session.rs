//! `wire-probe session`: framed TCP 4699 capture, typed summaries, handshake
//! (`0x17` challenge reply, `0x11` then `0x0b`) and `0x09` timing acks.

use std::{
    io::{
        self,
        Read,
        Write,
    },
    net::TcpStream,
    thread,
    time::{
        Duration,
        Instant,
    },
};

use phone_as_webcam_proto::{
    passcode_hash,
    Challenge,
    Codec,
    FormatEntry,
    FormatList,
    Frame,
    FrameBuffer,
    VideoFrame,
    MSG_CHALLENGE,
    MSG_FORMAT_LIST,
    MSG_VIDEO,
};

use crate::{
    ack::AckTracker,
    args::{
        AckMode,
        SessionArgs,
    },
    capture::Recorder,
    handshake::{
        plan_handshake,
        PlanError,
    },
    summary::{
        codec_name,
        format_rx_line,
        format_tx_line,
        msg_type_label,
    },
};

/// Socket read chunk size (frames may span any number of chunks).
pub const READ_CHUNK_LEN: usize = 64 * 1024;
/// Read timeout used to poll deadlines while waiting for the next frame.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// Socket write timeout for control replies and acks.
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
/// After an impossible handshake aborts, keep capturing initial frames until
/// the phone has been idle this long, then stop.
pub const HANDSHAKE_IDLE_GRACE: Duration = Duration::from_millis(750);

struct SessionConfig {
    duration: Duration,
    codec: Codec,
    explicit_format: Option<FormatEntry>,
    audio_enable: bool,
    passcode_hash: Option<u64>,
    ack_mode: AckMode,
    ack_delay: Duration,
    max_bytes: u64,
}

impl SessionConfig {
    fn from_args(args: &SessionArgs) -> Self {
        // passcode_hash("") == 0 means "no passcode"; treat it as unusable.
        let hash = args
            .passcode
            .as_deref()
            .map(passcode_hash)
            .filter(|&value| value != 0);
        Self {
            duration: Duration::from_secs(args.seconds),
            codec: args.codec,
            explicit_format: args.explicit_format,
            audio_enable: args.audio_enable,
            passcode_hash: hash,
            ack_mode: args.ack_mode,
            ack_delay: Duration::from_millis(args.ack_delay_ms),
            max_bytes: args.max_bytes,
        }
    }
}

struct SessionStats {
    rx_frames: u64,
    rx_bytes: u64,
    rx_by_type: [u64; 256],
    rx_bytes_by_type: [u64; 256],
    decode_errors: u64,
    malformed_frame_errors: u64,
    partial_tail_bytes: usize,
    tx_host_constants: u64,
    tx_format_select: u64,
    tx_challenge_replies: u64,
    handshake_sent: bool,
    selected_format: Option<FormatEntry>,
    challenge_seen: Option<Challenge>,
    challenge_answered: bool,
    stop_reason: &'static str,
}

impl SessionStats {
    fn new() -> Self {
        Self {
            rx_frames: 0,
            rx_bytes: 0,
            rx_by_type: [0; 256],
            rx_bytes_by_type: [0; 256],
            decode_errors: 0,
            malformed_frame_errors: 0,
            partial_tail_bytes: 0,
            tx_host_constants: 0,
            tx_format_select: 0,
            tx_challenge_replies: 0,
            handshake_sent: false,
            selected_format: None,
            challenge_seen: None,
            challenge_answered: false,
            stop_reason: "running",
        }
    }
}

struct Session {
    config: SessionConfig,
    recorder: Recorder,
    fb: FrameBuffer,
    start: Instant,
    last_rx_at: Option<Instant>,
    stats: SessionStats,
    ack: AckTracker,
    fatal_handshake: Option<String>,
}

impl Session {
    fn timestamp_ms(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn note(&mut self, message: &str) -> Result<(), String> {
        let line = format!("timestamp_ms={} note | {message}", self.timestamp_ms());
        self.recorder
            .line(&line)
            .map_err(|err| format!("failed to write summary log: {err}"))
    }

    fn note_best_effort(&mut self, message: &str) {
        if let Err(err) = self.note(message) {
            eprintln!("warning: {err}");
        }
    }

    fn send_frame(
        &mut self,
        stream: &mut TcpStream,
        frame: &Frame,
        summary_override: Option<&str>,
    ) -> Result<(), String> {
        let bytes = frame
            .encode()
            .map_err(|err| format!("failed to encode TX 0x{:02x} frame: {err}", frame.msg_type))?;
        stream.write_all(&bytes).map_err(|err| {
            format!(
                "failed to send TX 0x{:02x} frame ({} bytes): {err}",
                frame.msg_type,
                bytes.len()
            )
        })?;
        let timestamp_ms = self.timestamp_ms();
        let line = match summary_override {
            Some(summary) => format!(
                "timestamp_ms={timestamp_ms} tx type=0x{:02x}({}) total_len={} | {summary}",
                frame.msg_type,
                msg_type_label(frame.msg_type),
                frame.total_len()
            ),
            None => format_tx_line(timestamp_ms, frame, self.config.codec),
        };
        self.recorder
            .line(&line)
            .map_err(|err| format!("failed to write summary log: {err}"))
    }

    fn handle_raw(&mut self, stream: &mut TcpStream, chunk: &[u8]) -> Result<(), String> {
        let chunk_len =
            u64::try_from(chunk.len()).map_err(|_| "read chunk length overflow".to_owned())?;
        self.stats.rx_bytes = self.stats.rx_bytes.saturating_add(chunk_len);
        self.recorder
            .raw(chunk)
            .map_err(|err| format!("failed to write stream_raw.bin: {err}"))?;
        if let Err(err) = self.fb.push(chunk) {
            self.stats.malformed_frame_errors += 1;
            self.stats.stop_reason = "malformed_frame";
            let message = format!(
                "malformed frame from phone after {} RX bytes: {err}",
                self.stats.rx_bytes
            );
            self.note_best_effort(&format!("error: {message}"));
            return Err(message);
        }
        loop {
            match self.fb.pop_frame() {
                Ok(Some(frame)) => self.handle_frame(stream, &frame)?,
                Ok(None) => return Ok(()),
                Err(err) => {
                    self.stats.malformed_frame_errors += 1;
                    self.stats.stop_reason = "malformed_frame";
                    let message = format!(
                        "malformed frame from phone after {} RX bytes: {err}",
                        self.stats.rx_bytes
                    );
                    self.note_best_effort(&format!("error: {message}"));
                    return Err(message);
                }
            }
        }
    }

    fn handle_frame(&mut self, stream: &mut TcpStream, frame: &Frame) -> Result<(), String> {
        let index = self.stats.rx_frames;
        let timestamp_ms = self.timestamp_ms();
        let log_line = format_rx_line(index, timestamp_ms, frame, self.config.codec);
        self.recorder
            .line(&log_line.line)
            .map_err(|err| format!("failed to write summary log: {err}"))?;
        self.stats.rx_frames += 1;
        let type_index = usize::from(frame.msg_type);
        self.stats.rx_by_type[type_index] += 1;
        let total_len = u64::try_from(frame.total_len()).unwrap_or(u64::MAX);
        self.stats.rx_bytes_by_type[type_index] =
            self.stats.rx_bytes_by_type[type_index].saturating_add(total_len);
        if !log_line.decode_ok {
            self.stats.decode_errors += 1;
        }
        self.recorder
            .frame(index, frame)
            .map_err(|err| format!("failed to write frame {index} file: {err}"))?;
        match frame.msg_type {
            MSG_CHALLENGE => self.handle_challenge(stream, frame)?,
            MSG_FORMAT_LIST => self.handle_format_list(stream, frame)?,
            MSG_VIDEO => self.handle_video(stream, frame)?,
            _ => {}
        }
        Ok(())
    }

    fn handle_challenge(&mut self, stream: &mut TcpStream, frame: &Frame) -> Result<(), String> {
        let challenge = match Challenge::from_frame(frame) {
            Ok(challenge) => challenge,
            Err(err) => {
                // Malformed 0x17: never proceed with an unanswerable challenge.
                if !self.stats.handshake_sent && self.fatal_handshake.is_none() {
                    let message = format!(
                        "passcode challenge 0x17 could not be decoded; not sending 0x11/0x0b: {err}"
                    );
                    self.note(&format!("error: {message}"))?;
                    self.fatal_handshake = Some(message);
                }
                return Ok(());
            }
        };
        self.stats.challenge_seen = Some(challenge);
        if self.fatal_handshake.is_some() {
            // Do not expose challenge XOR passcode hash after a handshake abort.
            self.note(&format!(
                "challenge 0x{:016x} received after handshake abort; not replying",
                challenge.challenge
            ))?;
            return Ok(());
        }
        if let Some(hash) = self.config.passcode_hash {
            if let Some(reply) = challenge.reply_for_hash(hash) {
                let reply_frame = reply
                    .to_frame()
                    .map_err(|err| format!("failed to encode 0x17 challenge reply: {err}"))?;
                self.send_frame(
                    stream,
                    &reply_frame,
                    Some("challenge reply sent (challenge XOR passcode hash; value omitted)"),
                )?;
                self.stats.tx_challenge_replies += 1;
                self.stats.challenge_answered = true;
            }
            return Ok(());
        }
        let message = if self.stats.handshake_sent {
            format!(
                "passcode challenge received (challenge=0x{:016x}) after the handshake was already sent, but no usable --passcode was provided; not sending a 0x17 reply. Re-run with --passcode <string> to authenticate.",
                challenge.challenge
            )
        } else {
            format!(
                "passcode challenge received (challenge=0x{:016x}) but no usable --passcode was provided; not sending a 0x17 reply or 0x0b. Re-run with --passcode <string>.",
                challenge.challenge
            )
        };
        self.note(&format!("error: {message}"))?;
        if self.fatal_handshake.is_none() {
            self.fatal_handshake = Some(message);
        }
        Ok(())
    }

    fn handle_format_list(&mut self, stream: &mut TcpStream, frame: &Frame) -> Result<(), String> {
        let list = match FormatList::from_frame(frame) {
            Ok(list) => list,
            Err(err) => {
                if !self.stats.handshake_sent && self.fatal_handshake.is_none() {
                    let message = format!(
                        "format list 0x0a could not be decoded; not sending 0x11/0x0b: {err}"
                    );
                    self.note(&format!("error: {message}"))?;
                    self.fatal_handshake = Some(message);
                }
                return Ok(());
            }
        };
        if self.stats.handshake_sent {
            self.note(&format!(
                "note: additional 0x0a format list received (count={}); ignoring for negotiation because 0x0b is sent only once",
                list.formats.len()
            ))?;
            return Ok(());
        }
        if let Some(message) = self.fatal_handshake.clone() {
            self.note(&format!("handshake skipped: {message}"))?;
            return Ok(());
        }
        match plan_handshake(
            &list,
            self.config.explicit_format,
            self.config.codec,
            self.config.audio_enable,
        ) {
            Ok(plan) => {
                // Required order: 0x11 HostConstants before 0x0b FormatSelect.
                let frames = plan.tx_frames();
                self.send_frame(stream, frames[0], None)?;
                self.stats.tx_host_constants += 1;
                self.send_frame(stream, frames[1], None)?;
                self.stats.tx_format_select += 1;
                self.stats.handshake_sent = true;
                self.stats.selected_format = Some(plan.chosen);
                self.note(&format!(
                    "handshake sent: 0x11 host_constants (12,17) then 0x0b format_select width={} height={} fps={} codec={}({}) audio_enable={}",
                    plan.chosen.width,
                    plan.chosen.height,
                    plan.chosen.fps,
                    self.config.codec.to_raw(),
                    codec_name(self.config.codec),
                    self.config.audio_enable
                ))?;
            }
            Err(err) => {
                let message = match err {
                    PlanError::EmptyFormatList => {
                        "format list 0x0a has zero entries; cannot choose a format and will not send 0x11/0x0b. Capturing initial frames and exiting.".to_owned()
                    }
                    other => format!("cannot prepare 0x0b format selection: {other}"),
                };
                self.note(&format!("error: {message}"))?;
                self.fatal_handshake = Some(message);
            }
        }
        Ok(())
    }

    fn handle_video(&mut self, stream: &mut TcpStream, frame: &Frame) -> Result<(), String> {
        let Ok(video) = VideoFrame::from_frame(frame) else {
            // Malformed video payload: logged already; never send an ack for it.
            self.ack.on_video_without_ack();
            return Ok(());
        };
        match self.config.ack_mode {
            AckMode::Off => self.ack.on_video_without_ack(),
            AckMode::Receive => {
                let remaining = self.config.duration.saturating_sub(self.start.elapsed());
                if remaining.is_zero() {
                    // Deadline already passed while draining buffered frames.
                    self.ack.on_video_without_ack();
                    return Ok(());
                }
                // Never sleep past the session deadline, even for large delays.
                let delay = self.config.ack_delay.min(remaining);
                if !delay.is_zero() {
                    thread::sleep(delay);
                }
                let now = self.start.elapsed();
                if now >= self.config.duration {
                    self.ack.on_video_without_ack();
                    return Ok(());
                }
                let ack = self.ack.prepare_ack(video.pts_seconds, now);
                let ack_frame = ack
                    .to_frame()
                    .map_err(|err| format!("failed to encode 0x09 timing ack: {err}"))?;
                self.send_frame(stream, &ack_frame, None)?;
                let sent_at = self.start.elapsed();
                self.ack.record_sent(sent_at, ack.interval);
            }
        }
        Ok(())
    }

    fn handshake_idle_expired(&self) -> bool {
        if self.stats.handshake_sent || self.fatal_handshake.is_none() {
            return false;
        }
        let reference = self.last_rx_at.unwrap_or(self.start);
        reference.elapsed() >= HANDSHAKE_IDLE_GRACE
    }

    fn run(&mut self, stream: &mut TcpStream) -> Result<(), String> {
        let mut chunk = vec![0u8; READ_CHUNK_LEN];
        loop {
            if self.start.elapsed() >= self.config.duration {
                self.stats.stop_reason = "seconds_elapsed";
                break;
            }
            if self.stats.rx_bytes >= self.config.max_bytes {
                self.stats.stop_reason = "max_bytes_reached";
                break;
            }
            if self.handshake_idle_expired() {
                self.stats.stop_reason = "handshake_aborted";
                break;
            }
            let remaining = self.config.max_bytes.saturating_sub(self.stats.rx_bytes);
            let max_read = usize::try_from(remaining)
                .unwrap_or(usize::MAX)
                .min(chunk.len());
            if max_read == 0 {
                self.stats.stop_reason = "max_bytes_reached";
                break;
            }
            let read_slice = chunk
                .get_mut(..max_read)
                .ok_or_else(|| "read slice out of bounds".to_owned())?;
            match stream.read(read_slice) {
                Ok(0) => {
                    self.stats.stop_reason = "peer_closed";
                    break;
                }
                Ok(n) => {
                    self.last_rx_at = Some(Instant::now());
                    let data = chunk
                        .get(..n)
                        .ok_or_else(|| "read length out of bounds".to_owned())?;
                    if let Err(err) = self.handle_raw(stream, data) {
                        if self.stats.stop_reason == "running" {
                            self.stats.stop_reason = "error";
                        }
                        return Err(err);
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    // Poll interval elapsed; re-check deadlines and idle grace.
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::ConnectionReset
                            | io::ErrorKind::ConnectionAborted
                            | io::ErrorKind::BrokenPipe
                            | io::ErrorKind::UnexpectedEof
                    ) =>
                {
                    // EOF/reset is the normal disconnect signal for Android.
                    self.stats.stop_reason = "peer_reset";
                    break;
                }
                Err(err) => {
                    self.stats.stop_reason = "read_error";
                    return Err(format!("failed to read from phone: {err}"));
                }
            }
        }
        Ok(())
    }

    fn build_footer(&self) -> String {
        let mut lines: Vec<String> = Vec::new();
        lines.push("--- session summary ---".to_owned());
        lines.push(format!(
            "rx_frames={} rx_bytes={} stop_reason={} handshake_sent={}",
            self.stats.rx_frames,
            self.stats.rx_bytes,
            self.stats.stop_reason,
            self.stats.handshake_sent
        ));
        if let Some(chosen) = self.stats.selected_format {
            lines.push(format!(
                "selected_format={}x{}@{} codec={}({}) audio_enable={}",
                chosen.width,
                chosen.height,
                chosen.fps,
                self.config.codec.to_raw(),
                codec_name(self.config.codec),
                self.config.audio_enable
            ));
        }
        if let Some(challenge) = self.stats.challenge_seen {
            lines.push(format!(
                "challenge=0x{:016x} answered={}",
                challenge.challenge, self.stats.challenge_answered
            ));
        }
        lines.push(format!(
            "tx: host_constants={} format_select={} timing_ack={} challenge_replies={}",
            self.stats.tx_host_constants,
            self.stats.tx_format_select,
            self.ack.sent(),
            self.stats.tx_challenge_replies
        ));
        lines.push(format!(
            "ack: mode={} delay_ms={} video_seen={} acks_sent={} last_interval={} render_duration={}",
            self.config.ack_mode.label(),
            self.config.ack_delay.as_millis(),
            self.ack.video_seen(),
            self.ack.sent(),
            self.ack.last_interval(),
            self.ack.last_render()
        ));
        lines.push(format!(
            "decode_errors={} malformed_frame_errors={} partial_tail_bytes={}",
            self.stats.decode_errors,
            self.stats.malformed_frame_errors,
            self.stats.partial_tail_bytes
        ));
        lines.push("rx_by_type:".to_owned());
        for (index, count) in self.stats.rx_by_type.iter().enumerate() {
            if *count > 0 {
                let msg_type = u8::try_from(index).unwrap_or(0);
                let bytes = self.stats.rx_bytes_by_type.get(index).copied().unwrap_or(0);
                lines.push(format!(
                    "  type=0x{msg_type:02x}({}) count={count} bytes={bytes}",
                    msg_type_label(msg_type)
                ));
            }
        }
        lines.join("\n")
    }

    fn finish(&mut self) -> Result<(), String> {
        let leftover = self.fb.buffered_len();
        if leftover > 0 {
            self.stats.partial_tail_bytes = leftover;
            self.note(&format!(
                "warning: stream ended with {leftover} trailing byte(s) of an incomplete frame (partial frame ignored)"
            ))?;
        }
        if self.stats.stop_reason == "running" {
            self.stats.stop_reason = "stopped";
        }
        let footer = self.build_footer();
        for line in footer.lines() {
            self.recorder
                .line(line)
                .map_err(|err| format!("failed to write summary log: {err}"))?;
        }
        self.recorder
            .finish()
            .map_err(|err| format!("failed to flush capture files: {err}"))
    }
}

/// Execute `wire-probe session`.
///
/// # Errors
///
/// Returns a clear error string on connect/IO failures, malformed framing,
/// typed-decode failures, impossible handshakes (missing passcode or zero
/// format entries), or TX failures.
pub fn run_session(args: &SessionArgs) -> Result<(), String> {
    let mut stream = TcpStream::connect((args.host.as_str(), args.port))
        .map_err(|err| format!("failed to connect to {}:{}: {err}", args.host, args.port))?;
    let _ = stream.set_nodelay(true);
    stream
        .set_read_timeout(Some(POLL_INTERVAL))
        .map_err(|err| format!("failed to set read timeout: {err}"))?;
    stream
        .set_write_timeout(Some(WRITE_TIMEOUT))
        .map_err(|err| format!("failed to set write timeout: {err}"))?;
    let start = Instant::now();
    let recorder = Recorder::new(args.out.as_deref()).map_err(|err| match &args.out {
        Some(dir) => format!(
            "failed to open capture output in '{}': {err}",
            dir.display()
        ),
        None => format!("failed to open output: {err}"),
    })?;
    if let Some(dir) = &args.out {
        println!(
            "capture: connected to {}:{}; saving fixtures to '{}'",
            args.host,
            args.port,
            dir.display()
        );
    }
    let mut session = Session {
        config: SessionConfig::from_args(args),
        recorder,
        fb: FrameBuffer::new(),
        start,
        last_rx_at: None,
        stats: SessionStats::new(),
        ack: AckTracker::new(),
        fatal_handshake: None,
    };
    let run_result = session.run(&mut stream);
    let finish_result = session.finish();
    match (run_result, finish_result) {
        (Err(run_err), Err(finish_err)) => {
            eprintln!("warning: {finish_err}");
            return Err(run_err);
        }
        (Err(run_err), Ok(())) => return Err(run_err),
        (Ok(()), Err(finish_err)) => return Err(finish_err),
        (Ok(()), Ok(())) => {}
    }
    if let Some(message) = &session.fatal_handshake {
        return Err(message.clone());
    }
    if session.stats.decode_errors > 0 {
        return Err(format!(
            "{} frame(s) failed typed decoding; raw bytes and summary were captured",
            session.stats.decode_errors
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        net::TcpListener,
        path::{
            Path,
            PathBuf,
        },
        sync::atomic::{
            AtomicU64,
            Ordering,
        },
    };

    use phone_as_webcam_proto::{
        AudioFrame,
        CameraList,
        DeviceBlock,
        FormatSelect,
        FrameHeader,
        HostConstants,
        TimingAck,
    };

    use super::*;
    use crate::{
        args::{
            parse_args,
            Command,
        },
        capture::{
            frame_file_name,
            STREAM_RAW_FILE,
            SUMMARY_FILE,
        },
    };

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    fn unique_temp_dir(tag: &str) -> PathBuf {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("wire-probe-{tag}-{}-{id}", std::process::id()))
    }

    fn session_args(port: u16, out: Option<&Path>, extra: &[&str]) -> SessionArgs {
        let port_text = port.to_string();
        let mut raw: Vec<String> = vec![
            "session".to_owned(),
            "--host".to_owned(),
            "127.0.0.1".to_owned(),
            "--port".to_owned(),
            port_text,
        ];
        if let Some(dir) = out {
            raw.push("--out".to_owned());
            raw.push(dir.to_string_lossy().into_owned());
        }
        raw.extend(extra.iter().map(|item| (*item).to_owned()));
        match parse_args(raw).expect("test args parse") {
            Command::Session(args) => args,
            other => panic!("expected session args, got {other:?}"),
        }
    }

    fn encode_frames(frames: &[Frame]) -> Vec<u8> {
        let mut out = Vec::new();
        for frame in frames {
            frame.encode_into(&mut out).expect("frame encodes");
        }
        out
    }

    fn read_frame_from(stream: &mut TcpStream) -> Frame {
        let mut header_bytes = [0u8; 4];
        stream
            .read_exact(&mut header_bytes)
            .expect("read frame header");
        let header = FrameHeader::parse(header_bytes).expect("valid header");
        let mut payload = vec![0u8; header.payload_len()];
        stream.read_exact(&mut payload).expect("read frame payload");
        Frame::new(header.msg_type(), payload).expect("valid frame")
    }

    fn bind_loopback() -> (TcpListener, u16) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().expect("local addr").port();
        (listener, port)
    }

    /// Assert that the probe sends nothing for 200 ms.
    fn expect_no_tx(sock: &mut TcpStream, context: &str) {
        sock.set_read_timeout(Some(Duration::from_millis(200)))
            .expect("server timeout");
        let mut buf = [0u8; 64];
        match sock.read(&mut buf) {
            Ok(n) => panic!("probe sent {n} bytes {context}"),
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(err) => panic!("unexpected server read error {context}: {err}"),
        }
    }

    fn initial_frames(with_challenge: Option<u64>, formats: Vec<FormatEntry>) -> Vec<Frame> {
        let mut frames = Vec::new();
        if let Some(challenge) = with_challenge {
            frames.push(Challenge::new(challenge).to_frame().expect("challenge"));
        }
        frames.push(
            DeviceBlock::android([0x11; 16], "Loopback Phone")
                .to_frame()
                .expect("device"),
        );
        frames.push(FormatList::new(3, formats).to_frame().expect("formats"));
        frames.push(
            CameraList::new(0, vec!["Back".to_owned(), "Front".to_owned()])
                .to_frame()
                .expect("cameras"),
        );
        frames
    }

    fn annex_b_keyframe() -> Vec<u8> {
        vec![
            0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1f, 0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80, 0, 0, 0, 1,
            0x65, 0x88, 0x84,
        ]
    }

    #[test]
    fn config_treats_empty_passcode_as_unusable() {
        let args = session_args(4699, None, &["--passcode", ""]);
        assert!(SessionConfig::from_args(&args).passcode_hash.is_none());

        let args = session_args(4699, None, &["--passcode", "123456"]);
        assert_eq!(
            SessionConfig::from_args(&args).passcode_hash,
            Some(passcode_hash("123456"))
        );
    }

    fn verify_capture_files(
        out_dir: &Path,
        expected_raw: &[u8],
        expected_files: &[(u64, u8, usize, Vec<u8>)],
    ) {
        assert_eq!(
            fs::read(out_dir.join(STREAM_RAW_FILE)).expect("raw file"),
            expected_raw
        );
        for (index, msg_type, total_len, bytes) in expected_files {
            let path = out_dir.join(frame_file_name(*index, *msg_type, *total_len));
            assert_eq!(
                fs::read(&path).expect("frame file"),
                *bytes,
                "{}",
                path.display()
            );
        }
        let entry_count = fs::read_dir(out_dir).expect("read dir").count();
        assert_eq!(entry_count, 2 + expected_files.len());
    }

    fn verify_full_summary(out_dir: &Path) {
        let summary = fs::read_to_string(out_dir.join(SUMMARY_FILE)).expect("summary");
        for needle in [
            "timestamp_ms=",
            "frame=000 type=0x01(device) total_len=280",
            "camera_list count=2",
            "tx type=0x11(host_constants) total_len=12",
            "tx type=0x0b(format_select) total_len=24",
            "tx type=0x09(timing_ack) total_len=16",
            "framing=annex-b",
            "handshake_sent=true",
            "rx_bytes=",
            "stop_reason=peer_closed",
            "tx: host_constants=1 format_select=1 timing_ack=2",
            "type=0x08(video) count=2",
            "type=0x07(audio) count=1",
            "decode_errors=0 malformed_frame_errors=0 partial_tail_bytes=0",
        ] {
            assert!(summary.contains(needle), "missing {needle:?} in {summary}");
        }
    }

    fn full_session_server(
        listener: &TcpListener,
        init_bytes: &[u8],
        video1_bytes: &[u8],
        audio_bytes: &[u8],
        video2_bytes: &[u8],
    ) {
        let (mut sock, _) = listener.accept().expect("accept");
        sock.set_read_timeout(Some(Duration::from_secs(3)))
            .expect("server timeout");
        sock.write_all(init_bytes).expect("send initial frames");

        let constants_frame = read_frame_from(&mut sock);
        let select_frame = read_frame_from(&mut sock);
        assert_eq!(constants_frame.msg_type, 0x11);
        assert_eq!(
            HostConstants::from_frame(&constants_frame).expect("0x11 decodes"),
            HostConstants::DEFAULT
        );
        assert_eq!(select_frame.msg_type, 0x0b);
        assert_eq!(
            FormatSelect::from_frame(&select_frame).expect("0x0b decodes"),
            FormatSelect::new(true, Codec::H264, 1280, 720, 30.0).expect("valid select")
        );

        sock.write_all(video1_bytes).expect("send video1");
        let ack1_frame = read_frame_from(&mut sock);
        assert_eq!(ack1_frame.msg_type, 0x09);
        let ack1 = TimingAck::from_frame(&ack1_frame).expect("ack1 decodes");
        assert_eq!(ack1.echo_ts, 1.25);
        assert_eq!(ack1.interval, 0.0);
        assert_eq!(ack1.render_duration, 0.0);

        sock.write_all(audio_bytes).expect("send audio");
        sock.write_all(video2_bytes).expect("send video2");
        let ack2_frame = read_frame_from(&mut sock);
        assert_eq!(ack2_frame.msg_type, 0x09);
        let ack2 = TimingAck::from_frame(&ack2_frame).expect("ack2 decodes");
        assert_eq!(ack2.echo_ts, 1.3);
        assert_eq!(ack2.render_duration, 0.0);
        drop(sock);
    }

    #[test]
    fn full_session_handshake_acks_and_capture_files() {
        let (listener, port) = bind_loopback();
        let out_dir = unique_temp_dir("session-full");
        let _ = fs::remove_dir_all(&out_dir);

        let init = initial_frames(
            None,
            vec![
                FormatEntry::new(640, 480, 30.0),
                FormatEntry::new(1280, 720, 30.0),
            ],
        );
        let device = init[0].clone();
        let audio = AudioFrame::new(vec![0x7c, 0x01, 0x02])
            .to_frame()
            .expect("audio");
        let video1 = VideoFrame::new(1.25, annex_b_keyframe())
            .expect("video")
            .to_frame()
            .expect("video frame");
        let video2 = VideoFrame::new(1.3, annex_b_keyframe())
            .expect("video")
            .to_frame()
            .expect("video frame");

        let init_bytes = encode_frames(&init);
        let audio_bytes = audio.encode().expect("audio bytes");
        let video1_bytes = video1.encode().expect("video1 bytes");
        let video2_bytes = video2.encode().expect("video2 bytes");
        let mut expected_raw = Vec::new();
        expected_raw.extend_from_slice(&init_bytes);
        expected_raw.extend_from_slice(&video1_bytes);
        expected_raw.extend_from_slice(&audio_bytes);
        expected_raw.extend_from_slice(&video2_bytes);

        let server_video1 = video1_bytes.clone();
        let server_audio = audio_bytes.clone();
        let server_video2 = video2_bytes.clone();
        let server = thread::spawn(move || {
            full_session_server(
                &listener,
                &init_bytes,
                &server_video1,
                &server_audio,
                &server_video2,
            );
        });

        let args = session_args(port, Some(&out_dir), &["--seconds", "5"]);
        run_session(&args).expect("session succeeds");
        server.join().expect("server checks pass");

        let expected_files = [
            (
                0u64,
                0x01u8,
                device.total_len(),
                device.encode().expect("enc"),
            ),
            (1, 0x0a, init[1].total_len(), init[1].encode().expect("enc")),
            (2, 0x18, init[2].total_len(), init[2].encode().expect("enc")),
            (3, 0x08, video1.total_len(), video1_bytes.clone()),
            (4, 0x07, audio.total_len(), audio_bytes.clone()),
            (5, 0x08, video2.total_len(), video2_bytes.clone()),
        ];
        verify_capture_files(&out_dir, &expected_raw, &expected_files);
        verify_full_summary(&out_dir);
        fs::remove_dir_all(&out_dir).expect("cleanup");
    }

    #[test]
    fn passcode_challenge_with_passcode_replies_before_handshake() {
        let (listener, port) = bind_loopback();
        let challenge_value = 0x1122_3344_5566_7788u64;
        let passcode = "123456";
        let expected_reply = Challenge::new(challenge_value)
            .reply(passcode)
            .expect("reply exists");
        let init = initial_frames(
            Some(challenge_value),
            vec![FormatEntry::new(1280, 720, 30.0)],
        );
        let init_bytes = encode_frames(&init);

        let server = thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            sock.set_read_timeout(Some(Duration::from_secs(3)))
                .expect("server timeout");
            sock.write_all(&init_bytes).expect("send initial frames");

            let reply_frame = read_frame_from(&mut sock);
            assert_eq!(reply_frame.msg_type, 0x17);
            assert_eq!(
                Challenge::from_frame(&reply_frame).expect("reply decodes"),
                expected_reply
            );
            let constants_frame = read_frame_from(&mut sock);
            let select_frame = read_frame_from(&mut sock);
            assert_eq!(constants_frame.msg_type, 0x11);
            assert_eq!(select_frame.msg_type, 0x0b);
            let select = FormatSelect::from_frame(&select_frame).expect("0x0b decodes");
            assert_eq!((select.width, select.height, select.fps), (1280, 720, 30.0));
            drop(sock);
        });

        let args = session_args(port, None, &["--seconds", "5", "--passcode", passcode]);
        run_session(&args).expect("authenticated session succeeds");
        server.join().expect("server checks pass");
    }

    #[test]
    fn challenge_without_passcode_sends_nothing_and_captures_initial_frames() {
        let (listener, port) = bind_loopback();
        let out_dir = unique_temp_dir("session-passcode-missing");
        let _ = fs::remove_dir_all(&out_dir);
        let challenge_value = 0x0f0e_0d0c_0b0a_0908u64;
        let init = initial_frames(
            Some(challenge_value),
            vec![FormatEntry::new(1280, 720, 30.0)],
        );
        let init_bytes = encode_frames(&init);
        let expected_raw = init_bytes.clone();

        let server = thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            sock.write_all(&init_bytes).expect("send initial frames");
            expect_no_tx(&mut sock, "despite unanswered challenge");
            drop(sock);
        });

        let args = session_args(port, Some(&out_dir), &["--seconds", "5"]);
        let err = run_session(&args).expect_err("session must fail without passcode");
        assert!(err.contains("--passcode"), "{err}");
        assert!(err.contains("0x0b"), "{err}");
        server.join().expect("server checks pass");

        assert_eq!(
            fs::read(out_dir.join(STREAM_RAW_FILE)).expect("raw file"),
            expected_raw
        );
        for (index, frame) in init.iter().enumerate() {
            let path = out_dir.join(frame_file_name(
                u64::try_from(index).expect("index"),
                frame.msg_type,
                frame.total_len(),
            ));
            assert!(path.exists(), "missing {}", path.display());
        }
        // Exactly the four initial frames were captured; nothing else.
        assert_eq!(
            fs::read_dir(&out_dir).expect("read dir").count(),
            2 + init.len()
        );
        let summary = fs::read_to_string(out_dir.join(SUMMARY_FILE)).expect("summary");
        assert!(
            summary.contains(&format!("challenge=0x{challenge_value:016x}")),
            "{summary}"
        );
        assert!(summary.contains("no usable --passcode"), "{summary}");
        assert!(summary.contains("handshake skipped"), "{summary}");
        assert!(summary.contains("handshake_sent=false"), "{summary}");
        assert!(summary.contains("answered=false"), "{summary}");
        assert!(!summary.contains("tx type=0x0b"), "{summary}");
        assert!(!summary.contains("tx type=0x11"), "{summary}");
        fs::remove_dir_all(&out_dir).expect("cleanup");
    }

    #[test]
    fn zero_entry_format_list_is_an_error_after_capture() {
        let (listener, port) = bind_loopback();
        let out_dir = unique_temp_dir("session-empty-formats");
        let _ = fs::remove_dir_all(&out_dir);
        let init = initial_frames(None, Vec::new());
        let init_bytes = encode_frames(&init);
        let expected_raw = init_bytes.clone();

        let server = thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            sock.write_all(&init_bytes).expect("send initial frames");
            expect_no_tx(&mut sock, "for empty format list");
            drop(sock);
        });

        let args = session_args(port, Some(&out_dir), &["--seconds", "5"]);
        let err = run_session(&args).expect_err("empty format list must fail");
        assert!(err.contains("zero entries"), "{err}");
        assert!(err.contains("0x0b"), "{err}");
        server.join().expect("server checks pass");

        assert_eq!(
            fs::read(out_dir.join(STREAM_RAW_FILE)).expect("raw file"),
            expected_raw
        );
        assert_eq!(
            fs::read_dir(&out_dir).expect("read dir").count(),
            2 + init.len()
        );
        let summary = fs::read_to_string(out_dir.join(SUMMARY_FILE)).expect("summary");
        assert!(
            summary.contains("format list 0x0a has zero entries"),
            "{summary}"
        );
        assert!(summary.contains("handshake_sent=false"), "{summary}");
        assert!(!summary.contains("tx type=0x0b"), "{summary}");
        fs::remove_dir_all(&out_dir).expect("cleanup");
    }

    #[test]
    fn malformed_frame_header_exits_nonzero_and_keeps_raw_bytes() {
        let (listener, port) = bind_loopback();
        let out_dir = unique_temp_dir("session-malformed");
        let _ = fs::remove_dir_all(&out_dir);
        let device = DeviceBlock::android([0x22; 16], "Bad Frame Phone")
            .to_frame()
            .expect("device");
        let device_bytes = device.encode().expect("device bytes");
        let bad_header = [0x02u8, 0x00, 0x00, 0x08]; // type 0x08, total len 2 (< 4)
        let mut wire = device_bytes.clone();
        wire.extend_from_slice(&bad_header);

        let server = thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            sock.write_all(&wire).expect("send malformed stream");
            drop(sock);
        });

        let args = session_args(port, Some(&out_dir), &["--seconds", "5"]);
        let err = run_session(&args).expect_err("malformed header must fail");
        assert!(err.contains("malformed frame"), "{err}");
        server.join().expect("server done");

        let raw = fs::read(out_dir.join(STREAM_RAW_FILE)).expect("raw file");
        assert_eq!(raw.len(), device_bytes.len() + 4);
        assert_eq!(&raw[raw.len() - 4..], &bad_header);
        assert!(out_dir
            .join(frame_file_name(0, 0x01, device.total_len()))
            .exists());
        let summary = fs::read_to_string(out_dir.join(SUMMARY_FILE)).expect("summary");
        assert!(summary.contains("malformed_frame_errors=1"), "{summary}");
        assert!(summary.contains("malformed frame from phone"), "{summary}");
        fs::remove_dir_all(&out_dir).expect("cleanup");
    }

    #[test]
    fn partial_trailing_frame_is_reported_and_ignored() {
        let (listener, port) = bind_loopback();
        let out_dir = unique_temp_dir("session-partial");
        let _ = fs::remove_dir_all(&out_dir);
        let device = DeviceBlock::android([0x33; 16], "Partial Phone")
            .to_frame()
            .expect("device");
        let device_bytes = device.encode().expect("device bytes");
        let video = VideoFrame::new(0.5, annex_b_keyframe())
            .expect("video")
            .to_frame()
            .expect("video frame");
        let video_bytes = video.encode().expect("video bytes");
        let partial = video_bytes[..10].to_vec();
        let mut wire = device_bytes;
        wire.extend_from_slice(&partial);
        let wire_for_raw = wire.clone();

        let server = thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            sock.write_all(&wire).expect("send partial stream");
            drop(sock);
        });

        let args = session_args(port, Some(&out_dir), &["--seconds", "5"]);
        run_session(&args).expect("partial tail is handled gracefully");
        server.join().expect("server done");

        assert_eq!(
            fs::read(out_dir.join(STREAM_RAW_FILE)).expect("raw file"),
            wire_for_raw
        );
        assert!(out_dir
            .join(frame_file_name(0, 0x01, device.total_len()))
            .exists());
        let summary = fs::read_to_string(out_dir.join(SUMMARY_FILE)).expect("summary");
        assert!(
            summary.contains("trailing byte(s) of an incomplete frame"),
            "{summary}"
        );
        assert!(summary.contains("partial_tail_bytes=10"), "{summary}");
        assert!(summary.contains("rx_frames=1"), "{summary}");
        fs::remove_dir_all(&out_dir).expect("cleanup");
    }

    #[test]
    fn max_bytes_bounds_capture_and_stops_early() {
        let (listener, port) = bind_loopback();
        let out_dir = unique_temp_dir("session-max-bytes");
        let _ = fs::remove_dir_all(&out_dir);
        let device = DeviceBlock::android([0x44; 16], "Capped Phone")
            .to_frame()
            .expect("device");
        let mut wire = device.encode().expect("device bytes");
        // Valid header declaring a 1,000,000-byte type 0x08 frame, then only 16
        // payload bytes inside the 300-byte cap, plus extra bytes beyond it.
        wire.extend_from_slice(&[0x40, 0x42, 0x0f, 0x08]);
        wire.extend_from_slice(&[0xaa; 16]);
        wire.extend_from_slice(&[0xbb; 100]);
        let expected_raw = wire[..300].to_vec();

        let server = thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            sock.write_all(&wire).expect("send capped stream");
            drop(sock);
        });

        let args = session_args(
            port,
            Some(&out_dir),
            &["--seconds", "5", "--max-bytes", "300"],
        );
        run_session(&args).expect("max-bytes stop is graceful");
        server.join().expect("server done");

        assert_eq!(
            fs::read(out_dir.join(STREAM_RAW_FILE)).expect("raw file"),
            expected_raw
        );
        let summary = fs::read_to_string(out_dir.join(SUMMARY_FILE)).expect("summary");
        assert!(summary.contains("rx_bytes=300"), "{summary}");
        assert!(
            summary.contains("stop_reason=max_bytes_reached"),
            "{summary}"
        );
        assert!(summary.contains("partial_tail_bytes=20"), "{summary}");
        assert!(summary.contains("rx_frames=1"), "{summary}");
        fs::remove_dir_all(&out_dir).expect("cleanup");
    }

    #[test]
    fn no_ack_mode_sends_no_timing_acks() {
        let (listener, port) = bind_loopback();
        let init = initial_frames(None, vec![FormatEntry::new(1280, 720, 30.0)]);
        let init_bytes = encode_frames(&init);
        let video = VideoFrame::new(0.75, annex_b_keyframe())
            .expect("video")
            .to_frame()
            .expect("video frame");
        let video_bytes = video.encode().expect("video bytes");

        let server = thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            sock.set_read_timeout(Some(Duration::from_secs(3)))
                .expect("server timeout");
            sock.write_all(&init_bytes).expect("send initial frames");
            let constants_frame = read_frame_from(&mut sock);
            let select_frame = read_frame_from(&mut sock);
            assert_eq!(constants_frame.msg_type, 0x11);
            assert_eq!(select_frame.msg_type, 0x0b);
            sock.write_all(&video_bytes).expect("send video");
            expect_no_tx(&mut sock, "in --no-ack mode");
            drop(sock);
        });

        let args = session_args(port, None, &["--seconds", "5", "--no-ack"]);
        run_session(&args).expect("no-ack session succeeds");
        server.join().expect("server checks pass");
    }

    fn read_handshake(sock: &mut TcpStream) {
        let constants_frame = read_frame_from(sock);
        let select_frame = read_frame_from(sock);
        assert_eq!(constants_frame.msg_type, 0x11);
        assert_eq!(
            HostConstants::from_frame(&constants_frame).expect("0x11 decodes"),
            HostConstants::DEFAULT
        );
        assert_eq!(select_frame.msg_type, 0x0b);
        assert_eq!(
            FormatSelect::from_frame(&select_frame).expect("0x0b decodes"),
            FormatSelect::new(true, Codec::H264, 1280, 720, 30.0).expect("valid select")
        );
    }

    #[test]
    fn duplicate_format_list_does_not_resend_handshake() {
        let (listener, port) = bind_loopback();
        let out_dir = unique_temp_dir("session-dup-formats");
        let _ = fs::remove_dir_all(&out_dir);
        let init = initial_frames(None, vec![FormatEntry::new(1280, 720, 30.0)]);
        let init_bytes = encode_frames(&init);
        let second_list = FormatList::new(1, vec![FormatEntry::new(640, 480, 30.0)])
            .to_frame()
            .expect("second format list")
            .encode()
            .expect("second list bytes");

        let server = thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            sock.set_read_timeout(Some(Duration::from_secs(3)))
                .expect("server timeout");
            sock.write_all(&init_bytes).expect("send initial frames");
            read_handshake(&mut sock);
            sock.write_all(&second_list).expect("send second 0x0a");
            expect_no_tx(&mut sock, "after a duplicate 0x0a");
            drop(sock);
        });

        let args = session_args(port, Some(&out_dir), &["--seconds", "5"]);
        run_session(&args).expect("duplicate 0x0a is ignored");
        server.join().expect("server checks pass");

        let summary = fs::read_to_string(out_dir.join(SUMMARY_FILE)).expect("summary");
        assert!(
            summary.contains("additional 0x0a format list received (count=1)"),
            "{summary}"
        );
        assert!(
            summary.contains("tx: host_constants=1 format_select=1 timing_ack=0"),
            "{summary}"
        );
        fs::remove_dir_all(&out_dir).expect("cleanup");
    }

    #[test]
    fn malformed_format_list_aborts_handshake_and_exits_nonzero() {
        let (listener, port) = bind_loopback();
        let out_dir = unique_temp_dir("session-bad-formats");
        let _ = fs::remove_dir_all(&out_dir);
        let device = DeviceBlock::android([0x55; 16], "Bad Format Phone")
            .to_frame()
            .expect("device");
        let bad_list = Frame::new(MSG_FORMAT_LIST, vec![0, 1, 2, 3]).expect("frame");
        let cameras = CameraList::new(0, vec!["Back".to_owned()])
            .to_frame()
            .expect("cameras");
        let wire = encode_frames(&[device, bad_list, cameras]);

        let server = thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            sock.write_all(&wire).expect("send malformed 0x0a stream");
            expect_no_tx(&mut sock, "for malformed 0x0a");
            drop(sock);
        });

        let args = session_args(port, Some(&out_dir), &["--seconds", "5"]);
        let err = run_session(&args).expect_err("malformed 0x0a must fail");
        assert!(
            err.contains("format list 0x0a could not be decoded"),
            "{err}"
        );
        server.join().expect("server checks pass");

        assert_eq!(fs::read_dir(&out_dir).expect("read dir").count(), 2 + 3);
        let summary = fs::read_to_string(out_dir.join(SUMMARY_FILE)).expect("summary");
        assert!(summary.contains("handshake_sent=false"), "{summary}");
        assert!(summary.contains("decode_errors=1"), "{summary}");
        assert!(!summary.contains("tx type=0x11"), "{summary}");
        assert!(!summary.contains("tx type=0x0b"), "{summary}");
        fs::remove_dir_all(&out_dir).expect("cleanup");
    }

    #[test]
    fn malformed_video_payload_is_not_acked_and_exits_nonzero() {
        let (listener, port) = bind_loopback();
        let out_dir = unique_temp_dir("session-bad-video");
        let _ = fs::remove_dir_all(&out_dir);
        let init = initial_frames(None, vec![FormatEntry::new(1280, 720, 30.0)]);
        let init_bytes = encode_frames(&init);
        // Framing is valid (type 0x08, total len 6) but payload is only 2
        // bytes, below the 4-byte pts field required by VideoFrame.
        let bad_video = Frame::new(MSG_VIDEO, vec![0x01, 0x02])
            .expect("frame")
            .encode()
            .expect("bytes");

        let server = thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            sock.set_read_timeout(Some(Duration::from_secs(3)))
                .expect("server timeout");
            sock.write_all(&init_bytes).expect("send initial frames");
            read_handshake(&mut sock);
            sock.write_all(&bad_video).expect("send malformed 0x08");
            expect_no_tx(&mut sock, "for malformed 0x08");
            drop(sock);
        });

        let args = session_args(port, Some(&out_dir), &["--seconds", "5"]);
        let err = run_session(&args).expect_err("malformed 0x08 must fail");
        assert!(err.contains("failed typed decoding"), "{err}");
        server.join().expect("server checks pass");

        let summary = fs::read_to_string(out_dir.join(SUMMARY_FILE)).expect("summary");
        assert!(summary.contains("DECODE_ERROR"), "{summary}");
        assert!(
            summary.contains("tx: host_constants=1 format_select=1 timing_ack=0"),
            "{summary}"
        );
        assert!(summary.contains("video_seen=1 acks_sent=0"), "{summary}");
        assert!(summary.contains("stop_reason=peer_closed"), "{summary}");
        fs::remove_dir_all(&out_dir).expect("cleanup");
    }

    #[test]
    fn ack_delay_is_applied_and_interval_tracks_previous_ack() {
        let (listener, port) = bind_loopback();
        let init = initial_frames(None, vec![FormatEntry::new(1280, 720, 30.0)]);
        let init_bytes = encode_frames(&init);
        let frames: Vec<Vec<u8>> = [1.0_f32, 2.0, 3.0]
            .iter()
            .map(|&pts| {
                VideoFrame::new(pts, annex_b_keyframe())
                    .expect("video")
                    .to_frame()
                    .expect("video frame")
                    .encode()
                    .expect("video bytes")
            })
            .collect();

        let server = thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            sock.set_read_timeout(Some(Duration::from_secs(3)))
                .expect("server timeout");
            sock.write_all(&init_bytes).expect("send initial frames");
            read_handshake(&mut sock);
            for (index, pts) in [1.0_f32, 2.0, 3.0].into_iter().enumerate() {
                let sent_at = Instant::now();
                sock.write_all(&frames[index]).expect("send video");
                let ack = TimingAck::from_frame(&read_frame_from(&mut sock)).expect("ack decodes");
                let turnaround = sent_at.elapsed();
                assert_eq!(ack.echo_ts, pts);
                assert_eq!(ack.render_duration, 0.0);
                if index == 0 {
                    assert_eq!(ack.interval, 0.0);
                } else {
                    assert!(
                        ack.interval >= 0.025,
                        "expected interval >= 0.025s (20 ms server gap + 15 ms ack delay), got {}",
                        ack.interval
                    );
                }
                assert!(
                    turnaround >= Duration::from_millis(10),
                    "ack arrived too fast ({turnaround:?}); --ack-delay-ms was not applied"
                );
                thread::sleep(Duration::from_millis(20));
            }
            drop(sock);
        });

        let args = session_args(port, None, &["--seconds", "5", "--ack-delay-ms", "15"]);
        run_session(&args).expect("delayed ack session succeeds");
        server.join().expect("server checks pass");
    }

    #[test]
    fn ack_delay_is_capped_by_session_deadline() {
        let (listener, port) = bind_loopback();
        let out_dir = unique_temp_dir("session-ack-cap");
        let _ = fs::remove_dir_all(&out_dir);
        let init = initial_frames(None, vec![FormatEntry::new(1280, 720, 30.0)]);
        let init_bytes = encode_frames(&init);
        let video = VideoFrame::new(1.0, annex_b_keyframe())
            .expect("video")
            .to_frame()
            .expect("video frame")
            .encode()
            .expect("video bytes");

        let server = thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            sock.set_read_timeout(Some(Duration::from_secs(3)))
                .expect("server timeout");
            sock.write_all(&init_bytes).expect("send initial frames");
            read_handshake(&mut sock);
            for _ in 0..3 {
                sock.write_all(&video).expect("send video");
            }
            // The delay would be 60 s uncapped; the probe must stop at ~1 s
            // without sending any late ack.
            let mut buf = [0u8; 64];
            match sock.read(&mut buf) {
                Ok(0) => {}
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                    ) => {}
                Ok(n) => panic!("probe sent {n} bytes after the deadline"),
                Err(err) => panic!("unexpected server read error: {err}"),
            }
        });

        let args = session_args(
            port,
            Some(&out_dir),
            &["--seconds", "1", "--ack-delay-ms", "60000"],
        );
        let started = Instant::now();
        run_session(&args).expect("capped ack delay session succeeds");
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(4),
            "ack delay was not capped: {elapsed:?}"
        );
        server.join().expect("server checks pass");

        let summary = fs::read_to_string(out_dir.join(SUMMARY_FILE)).expect("summary");
        assert!(summary.contains("stop_reason=seconds_elapsed"), "{summary}");
        assert!(summary.contains("delay_ms=60000"), "{summary}");
        // The probe may stop after the first blocked delay expires before
        // draining the remaining buffered frames, so require at least one
        // observed video but zero acks.
        let video_seen = summary
            .split("video_seen=")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(0);
        assert!(video_seen >= 1, "{summary}");
        assert!(summary.contains("acks_sent=0"), "{summary}");
        fs::remove_dir_all(&out_dir).expect("cleanup");
    }

    #[test]
    fn malformed_challenge_aborts_handshake_and_later_challenge_is_not_answered() {
        let (listener, port) = bind_loopback();
        let out_dir = unique_temp_dir("session-bad-challenge");
        let _ = fs::remove_dir_all(&out_dir);
        let bad_challenge = Frame::new(MSG_CHALLENGE, vec![0, 0, 0, 0]).expect("frame");
        let valid_challenge = Challenge::new(0x1234).to_frame().expect("challenge");
        let device = DeviceBlock::android([0x66; 16], "Bad Challenge Phone")
            .to_frame()
            .expect("device");
        let formats = FormatList::new(3, vec![FormatEntry::new(1280, 720, 30.0)])
            .to_frame()
            .expect("formats");
        let cameras = CameraList::new(0, vec!["Back".to_owned()])
            .to_frame()
            .expect("cameras");
        let wire = encode_frames(&[bad_challenge, valid_challenge, device, formats, cameras]);

        let server = thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            sock.write_all(&wire)
                .expect("send malformed challenge stream");
            expect_no_tx(&mut sock, "for malformed 0x17");
            drop(sock);
        });

        let args = session_args(
            port,
            Some(&out_dir),
            &["--seconds", "5", "--passcode", "123456"],
        );
        let err = run_session(&args).expect_err("malformed 0x17 must fail");
        assert!(
            err.contains("passcode challenge 0x17 could not be decoded"),
            "{err}"
        );
        server.join().expect("server checks pass");

        let frames_captured = 5;
        assert_eq!(
            fs::read_dir(&out_dir).expect("read dir").count(),
            2 + frames_captured
        );
        let summary = fs::read_to_string(out_dir.join(SUMMARY_FILE)).expect("summary");
        assert!(
            summary.contains("after handshake abort; not replying"),
            "{summary}"
        );
        assert!(
            summary.contains("challenge=0x0000000000001234 answered=false"),
            "{summary}"
        );
        assert!(summary.contains("handshake_sent=false"), "{summary}");
        assert!(summary.contains("decode_errors=1"), "{summary}");
        assert!(!summary.contains("tx type=0x17"), "{summary}");
        assert!(!summary.contains("tx type=0x11"), "{summary}");
        assert!(!summary.contains("tx type=0x0b"), "{summary}");
        fs::remove_dir_all(&out_dir).expect("cleanup");
    }
}
