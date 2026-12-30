//! Phase 2A direct-TCP session runner: handshake, RX/TX threads, bounded
//! compressed video queue, audio queue, 0x09 timing feedback, raw dumps.

use std::{
    collections::VecDeque,
    fmt,
    fs::File,
    io::{
        BufRead,
        BufWriter,
        ErrorKind,
        Read,
        Write,
    },
    net::{
        SocketAddr,
        TcpStream,
        ToSocketAddrs,
    },
    path::{
        Path,
        PathBuf,
    },
    sync::{
        atomic::{
            AtomicBool,
            AtomicU64,
            Ordering,
        },
        mpsc::{
            sync_channel,
            RecvTimeoutError,
            SyncSender,
            TrySendError,
        },
        Arc,
        Condvar,
        Mutex,
        PoisonError,
    },
    thread::{
        self,
        JoinHandle,
    },
    time::{
        Duration,
        Instant,
    },
};

use phone_as_webcam_media::{
    DriftConfig,
    PcmQueue,
    DEFAULT_AUDIO_BUFFER_SAMPLES,
};
use phone_as_webcam_proto::{
    passcode_hash,
    Codec,
    FocusAction,
    FormatEntry,
    FormatList,
    FormatSelect,
    FrameBuffer,
    HostConstants,
    Message,
    ProtoError,
    Session,
    SessionEvent,
    BUTTON_BATTERY,
};
#[cfg(target_os = "macos")]
use phone_as_webcam_sinks::MacAudioPublisher;
use phone_as_webcam_sinks::{
    audio_shm_dir,
    cross_session_shm_dir,
    AudioOutput,
    AudioSelection,
    AudioShmPublisher,
    CrossSessionShmPublisher,
    ShmFramePublisher,
    DEFAULT_AUDIO_RING_CAPACITY_FRAMES,
};
#[cfg(windows)]
use phone_as_webcam_sinks::{
    SarEndpoint,
    SarEndpointConfig,
};

use crate::{
    ack::AckTracker,
    args::{
        AckMode,
        AudioOutputMode,
        DecoderKind,
        HostConfig,
        VideoSinkMode,
        DEFAULT_PREVIEW_SHM_NAME,
    },
    battery::{
        BatteryChangeTracker,
        PhoneBattery,
    },
    decode::{
        native_factory_with_mode,
        null_factory,
        AudioDecoder,
        DecodedVideoFrame,
        DecoderFactory,
        EncodedVideoUnit,
        PixelFormat,
        VideoDecoder,
    },
    latency::{
        FrameTrace,
        LatencyLocal,
        LatencyProfiler,
        LatencySummary,
        LatencyThread,
        VideoStage,
    },
    media::{
        classify_access_unit,
        extract_param_sets,
        AccessUnitKind,
        ParamSets,
    },
    queue::{
        QueueStats,
        VideoChunk,
        VideoQueue,
        VideoQueueItem,
    },
    tx::{
        spawn_writer,
        TxHandle,
        TxStats,
    },
    ui::{
        self,
        PreviewHub,
        UiAudioStatus,
        UiPhase,
        UiRuntime,
    },
};

const READ_CHUNK: usize = 64 * 1024;

/// Host constants sent in `0x11` (and optionally `0x0c`). The macOS reference
/// host sends `{15, 15}`; other hosts keep the canonical `{12, 17}`.
#[cfg(target_os = "macos")]
const SESSION_HOST_CONSTANTS: HostConstants = HostConstants::MACOS;
#[cfg(not(target_os = "macos"))]
const SESSION_HOST_CONSTANTS: HostConstants = HostConstants::DEFAULT;

/// Fatal host/session error.
#[derive(Debug)]
pub enum HostError {
    Args(String),
    Resolve(String),
    Connect(String),
    Io(std::io::Error),
    Proto(ProtoError),
    Protocol(String),
    PasscodeRequired { challenge: u64 },
    Discovery(String),
    Interrupted,
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Args(s) => write!(f, "argument error: {s}"),
            Self::Resolve(s) => write!(f, "resolve error: {s}"),
            Self::Connect(s) => write!(f, "connect error: {s}"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Proto(e) => write!(f, "protocol error: {e}"),
            Self::Protocol(s) => write!(f, "protocol error: {s}"),
            Self::PasscodeRequired { challenge } => write!(
                f,
                "passcode required (0x17 challenge 0x{challenge:016x}); pass --passcode"
            ),
            Self::Discovery(s) => write!(f, "discovery error: {s}"),
            Self::Interrupted => write!(f, "interrupted by user (Ctrl-C)"),
        }
    }
}

impl std::error::Error for HostError {}

impl From<std::io::Error> for HostError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<ProtoError> for HostError {
    fn from(e: ProtoError) -> Self {
        Self::Proto(e)
    }
}

#[derive(Debug, Clone)]
pub struct SelectedFormat {
    pub selection: FormatSelect,
}

impl fmt::Display for SelectedFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}x{}@{} codec={} audio_enable={}",
            self.selection.width,
            self.selection.height,
            self.selection.fps,
            self.selection.codec.to_raw(),
            self.selection.audio_enable
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    SecondsElapsed,
    PeerClosed,
    Reset,
    UserStop,
    Error,
    Interrupted,
}

impl fmt::Display for StopReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SecondsElapsed => "seconds_elapsed",
            Self::PeerClosed => "peer_closed",
            Self::Reset => "reset",
            Self::UserStop => "user_stop",
            Self::Error => "error",
            Self::Interrupted => "interrupted",
        })
    }
}

/// Snapshot of host counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HostStats {
    pub rx_frames: u64,
    pub rx_bytes: u64,
    pub video_rx: u64,
    pub video_config_rx: u64,
    pub audio_rx: u64,
    pub control_rx: u64,
    pub unknown_rx: u64,
    pub video_processed: u64,
    pub video_skipped: u64,
    pub video_dropped_acks: u64,
    pub video_decoded: u64,
    pub video_decode_errors: u64,
    pub video_epoch_resets: u64,
    pub video_published: u64,
    pub video_publish_errors: u64,
    pub video_dropped_sink: u64,
    pub video_sink_resizes: u64,
    pub audio_processed: u64,
    pub audio_decoded: u64,
    pub audio_samples: u64,
    pub audio_bytes: u64,
    pub audio_dropped: u64,
    pub audio_decode_errors: u64,
    pub acks_sent: u64,
    pub challenge_replies: u64,
}

#[derive(Default)]
struct Stats {
    rx_frames: AtomicU64,
    rx_bytes: AtomicU64,
    video_rx: AtomicU64,
    video_config_rx: AtomicU64,
    audio_rx: AtomicU64,
    control_rx: AtomicU64,
    unknown_rx: AtomicU64,
    video_processed: AtomicU64,
    video_skipped: AtomicU64,
    video_dropped_acks: AtomicU64,
    video_decoded: AtomicU64,
    video_decode_errors: AtomicU64,
    video_epoch_resets: AtomicU64,
    video_published: AtomicU64,
    video_publish_errors: AtomicU64,
    video_dropped_sink: AtomicU64,
    video_sink_resizes: AtomicU64,
    audio_processed: AtomicU64,
    audio_decoded: AtomicU64,
    audio_samples: AtomicU64,
    audio_bytes: AtomicU64,
    audio_dropped: AtomicU64,
    audio_decode_errors: AtomicU64,
    acks_sent: AtomicU64,
    challenge_replies: AtomicU64,
}

impl Stats {
    fn inc(counter: &AtomicU64) {
        counter.fetch_add(1, Ordering::Relaxed);
    }
    fn add(counter: &AtomicU64, value: u64) {
        counter.fetch_add(value, Ordering::Relaxed);
    }
    fn snapshot(&self) -> HostStats {
        HostStats {
            rx_frames: self.rx_frames.load(Ordering::Relaxed),
            rx_bytes: self.rx_bytes.load(Ordering::Relaxed),
            video_rx: self.video_rx.load(Ordering::Relaxed),
            video_config_rx: self.video_config_rx.load(Ordering::Relaxed),
            audio_rx: self.audio_rx.load(Ordering::Relaxed),
            control_rx: self.control_rx.load(Ordering::Relaxed),
            unknown_rx: self.unknown_rx.load(Ordering::Relaxed),
            video_processed: self.video_processed.load(Ordering::Relaxed),
            video_skipped: self.video_skipped.load(Ordering::Relaxed),
            video_dropped_acks: self.video_dropped_acks.load(Ordering::Relaxed),
            video_decoded: self.video_decoded.load(Ordering::Relaxed),
            video_decode_errors: self.video_decode_errors.load(Ordering::Relaxed),
            video_epoch_resets: self.video_epoch_resets.load(Ordering::Relaxed),
            video_published: self.video_published.load(Ordering::Relaxed),
            video_publish_errors: self.video_publish_errors.load(Ordering::Relaxed),
            video_dropped_sink: self.video_dropped_sink.load(Ordering::Relaxed),
            video_sink_resizes: self.video_sink_resizes.load(Ordering::Relaxed),
            audio_processed: self.audio_processed.load(Ordering::Relaxed),
            audio_decoded: self.audio_decoded.load(Ordering::Relaxed),
            audio_samples: self.audio_samples.load(Ordering::Relaxed),
            audio_bytes: self.audio_bytes.load(Ordering::Relaxed),
            audio_dropped: self.audio_dropped.load(Ordering::Relaxed),
            audio_decode_errors: self.audio_decode_errors.load(Ordering::Relaxed),
            acks_sent: self.acks_sent.load(Ordering::Relaxed),
            challenge_replies: self.challenge_replies.load(Ordering::Relaxed),
        }
    }
}

struct DumpPaths {
    dir: PathBuf,
    video: PathBuf,
    audio: PathBuf,
    summary: PathBuf,
}

impl DumpPaths {
    fn new(dir: &Path, codec: Codec) -> Result<Self, HostError> {
        std::fs::create_dir_all(dir)?;
        let video = dir.join(match codec {
            Codec::H264 => "video.h264",
            Codec::Hevc => "video.hevc",
        });
        Ok(Self {
            dir: dir.to_path_buf(),
            video,
            audio: dir.join("audio_opus.bin"),
            summary: dir.join("summary.txt"),
        })
    }
}

/// Summary of an active/session-completed audio output sink.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioOutputSummary {
    pub device: String,
    pub sample_format: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub total_frames: u64,
    pub audio_frames: u64,
    pub prefill_frames: u64,
    pub underrun_frames: u64,
    pub trimmed_samples: u64,
    pub hard_trim_events: u64,
    pub queue_pushed: u64,
    pub queue_dropped: u64,
    pub stream_errors: u64,
    pub stream_error: Option<String>,
}

/// Summary of one session run.
#[derive(Debug, Clone)]
pub struct RunSummary {
    pub stop_reason: StopReason,
    pub selected: Option<SelectedFormat>,
    pub stats: HostStats,
    pub tx: TxStats,
    pub queue: Option<QueueStats>,
    pub dump_dir: Option<PathBuf>,
    pub dump_video: Option<PathBuf>,
    pub dump_audio: Option<PathBuf>,
    pub dump_summary: Option<PathBuf>,
    pub video_sink_name: Option<String>,
    pub audio_output: Option<AudioOutputSummary>,
    pub latency: Option<LatencySummary>,
    pub worker_errors: Vec<String>,
    pub peer_name: Option<String>,
    /// Last valid phone battery percentage reported over `0x10` button 13.
    pub phone_battery_last: Option<u8>,
}

/// Small bounded queue between the video decode worker and the frame sink
/// (SHM publisher). FIFO order is preserved; when full, the incoming (newest)
/// frame is dropped so rendered timestamps stay monotonic (drop-newest FIFO).
const DECODED_FRAME_QUEUE_CAPACITY: usize = 3;

struct DecodedFrameQueueInner {
    frames: VecDeque<DecodedVideoFrame>,
    closed: bool,
}

struct DecodedFrameQueue {
    capacity: usize,
    inner: Mutex<DecodedFrameQueueInner>,
    not_empty: Condvar,
}

impl DecodedFrameQueue {
    fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            inner: Mutex::new(DecodedFrameQueueInner {
                frames: VecDeque::new(),
                closed: false,
            }),
            not_empty: Condvar::new(),
        }
    }

    /// Enqueue without blocking. Returns false if the queue is full or closed.
    fn try_push(&self, frame: DecodedVideoFrame) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if inner.closed || inner.frames.len() >= self.capacity {
            return false;
        }
        inner.frames.push_back(frame);
        self.not_empty.notify_one();
        true
    }

    /// Pop the oldest frame, draining remaining frames after close.
    fn pop(&self, timeout: Duration) -> Option<DecodedVideoFrame> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(frame) = inner.frames.pop_front() {
                return Some(frame);
            }
            if inner.closed {
                return None;
            }
            let (guard, _) = self
                .not_empty
                .wait_timeout(inner, timeout)
                .unwrap_or_else(PoisonError::into_inner);
            inner = guard;
        }
    }

    fn close(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.closed = true;
        self.not_empty.notify_all();
    }
}

/// Host-side feeder process that forwards the NV12 mapping into the macOS
/// CoreMediaIO camera extension. Killing/joining it on drop prevents orphaned
/// helper processes when a session ends.
#[cfg(target_os = "macos")]
struct CameraFeedChild {
    child: std::process::Child,
}

#[cfg(target_os = "macos")]
impl Drop for CameraFeedChild {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(target_os = "macos")]
fn find_camera_feed_binary() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("PAW_CAMERA_FEED") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Some(path);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("paw-camera-feed");
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }
    let bundled = PathBuf::from("/Applications/phone-as-webcam.app/Contents/MacOS/paw-camera-feed");
    bundled.is_file().then_some(bundled)
}

#[cfg(target_os = "macos")]
fn start_camera_feed(shm_name: &str) -> Option<CameraFeedChild> {
    use std::process::{
        Command,
        Stdio,
    };
    let Some(binary) = find_camera_feed_binary() else {
        eprintln!(
            "[video-sink] note: paw-camera-feed helper not found; the virtual camera will not receive frames (set PAW_CAMERA_FEED or place it next to the host binary)"
        );
        return None;
    };
    match Command::new(&binary)
        .arg("--shm-name")
        .arg(shm_name)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Ok(child) => {
            println!(
                "[video-sink] camera feed helper started (\"{}\", shm \"{}\")",
                binary.display(),
                shm_name
            );
            Some(CameraFeedChild { child })
        }
        Err(e) => {
            eprintln!(
                "[video-sink] failed to start camera feed helper \"{}\": {e}",
                binary.display()
            );
            None
        }
    }
}

struct VideoSinkWorker {
    queue: Arc<DecodedFrameQueue>,
    join: Option<JoinHandle<()>>,
    #[cfg(target_os = "macos")]
    camera_feed: Option<CameraFeedChild>,
}

impl VideoSinkWorker {
    fn finish(mut self) -> Result<(), String> {
        self.queue.close();
        let result = match self.join.take() {
            Some(join) => match join.join() {
                Ok(()) => Ok(()),
                Err(_) => Err("video sink worker panicked".to_owned()),
            },
            None => Ok(()),
        };
        #[cfg(target_os = "macos")]
        {
            self.camera_feed.take();
        }
        result
    }
}

impl Drop for VideoSinkWorker {
    fn drop(&mut self) {
        self.queue.close();
    }
}

struct MediaWorkers {
    queue: Arc<VideoQueue>,
    audio_tx: Option<SyncSender<Vec<u8>>>,
    video_join: Option<JoinHandle<Result<(), String>>>,
    audio_join: Option<JoinHandle<Result<(), String>>>,
    video_sink: Option<VideoSinkWorker>,
    audio_output: Option<AudioOutput>,
    audio_open_error: Option<String>,
    video_sink_name: Option<String>,
    #[cfg(windows)]
    sar_endpoint: Option<SarEndpoint>,
}

/// Select a format from a `0x0a` list according to user overrides/defaults.
pub fn select_format(list: &FormatList, cfg: &HostConfig) -> Result<(FormatEntry, f32), HostError> {
    let usable: Vec<FormatEntry> = list
        .formats
        .iter()
        .copied()
        .filter(|e| e.width > 0 && e.height > 0 && e.fps.is_finite() && e.fps >= 1.0)
        .collect();
    if usable.is_empty() {
        return Err(HostError::Protocol(
            "phone advertised zero usable formats in 0x0a".to_owned(),
        ));
    }
    let preferred_fps = cfg.fps.unwrap_or(30.0);
    let (entry, desired_fps) = if let (Some(w), Some(h)) = (cfg.width, cfg.height) {
        let found = usable
            .iter()
            .filter(|e| e.width == w && e.height == h)
            .min_by(|a, b| {
                fps_distance(a.fps, preferred_fps)
                    .partial_cmp(&fps_distance(b.fps, preferred_fps))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .copied()
            .ok_or_else(|| {
                HostError::Protocol(format!(
                    "requested format {w}x{h} not advertised; available: {}",
                    format_list_string(list)
                ))
            })?;
        (found, cfg.fps.unwrap_or(found.fps))
    } else {
        let found = usable
            .iter()
            .copied()
            .find(|e| e.width == 1280 && e.height == 720 && approx_fps(e.fps, preferred_fps))
            .or_else(|| {
                usable
                    .iter()
                    .copied()
                    .find(|e| e.width == 1280 && e.height == 720)
            })
            .or_else(|| {
                usable
                    .iter()
                    .copied()
                    .find(|e| e.width == 640 && e.height == 480 && approx_fps(e.fps, preferred_fps))
            })
            .or_else(|| {
                usable
                    .iter()
                    .copied()
                    .find(|e| e.width == 640 && e.height == 480)
            })
            .or_else(|| usable.first().copied())
            .ok_or_else(|| HostError::Protocol("no usable advertised format".to_owned()))?;
        (found, cfg.fps.unwrap_or(found.fps))
    };
    if !desired_fps.is_finite() || desired_fps < 1.0 {
        return Err(HostError::Protocol(format!(
            "selected fps is invalid: {desired_fps}"
        )));
    }
    Ok((entry, desired_fps))
}

fn approx_fps(a: f32, b: f32) -> bool {
    (a - b).abs() <= 0.01
}
fn fps_distance(a: f32, b: f32) -> f32 {
    if a.is_finite() {
        (a - b).abs()
    } else {
        f32::INFINITY
    }
}

fn format_list_string(list: &FormatList) -> String {
    list.formats
        .iter()
        .map(|e| format!("{}x{}@{}", e.width, e.height, e.fps))
        .collect::<Vec<_>>()
        .join(", ")
}

fn resolve_and_connect(endpoint: &str, timeout: Duration) -> Result<TcpStream, HostError> {
    let addrs: Vec<SocketAddr> = endpoint
        .to_socket_addrs()
        .map_err(|e| HostError::Resolve(format!("{endpoint}: {e}")))?
        .collect();
    if addrs.is_empty() {
        return Err(HostError::Resolve(format!(
            "{endpoint}: resolved to no addresses"
        )));
    }
    let mut last_err = None;
    for addr in addrs {
        if crate::interrupt::interrupt_requested() {
            return Err(HostError::Interrupted);
        }
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => return Ok(stream),
            Err(e) => last_err = Some(format!("{addr}: {e}")),
        }
    }
    Err(HostError::Connect(
        last_err.unwrap_or_else(|| format!("{endpoint}: connect failed")),
    ))
}

/// Decoders created for the negotiated format before the handshake is sent.
struct MediaDecoders {
    video: Box<dyn VideoDecoder>,
    audio: Box<dyn AudioDecoder>,
}

struct MediaDumps {
    video: BufWriter<File>,
    audio: BufWriter<File>,
}

/// Create both decoders up front so decoder-init failures (e.g. unsupported
/// HEVC in the native factory or a missing audio backend) abort before the
/// phone is told to start streaming and before any dump files are touched.
fn create_decoders(
    factory: &Arc<dyn DecoderFactory>,
    codec: Codec,
    width: u32,
    height: u32,
) -> Result<MediaDecoders, HostError> {
    let video = factory
        .create_video(codec, width, height)
        .map_err(HostError::Protocol)?;
    let audio = factory.create_audio().map_err(HostError::Protocol)?;
    Ok(MediaDecoders { video, audio })
}

fn open_dumps(dump: Option<&DumpPaths>) -> Result<Option<MediaDumps>, HostError> {
    match dump {
        Some(d) => {
            let video = BufWriter::new(File::create(&d.video)?);
            let audio = match File::create(&d.audio) {
                Ok(file) => BufWriter::new(file),
                Err(e) => {
                    drop(video);
                    let _ = std::fs::remove_file(&d.video);
                    return Err(e.into());
                }
            };
            Ok(Some(MediaDumps { video, audio }))
        }
        None => Ok(None),
    }
}

fn start_media(
    config: &HostConfig,
    codec: Codec,
    width: u32,
    height: u32,
    audio_expected: bool,
    decoders: MediaDecoders,
    dumps: Option<MediaDumps>,
    preview: Option<PreviewHub>,
    device_name: &str,
    device_identity: &str,
    tx: &TxHandle,
    stats: Arc<Stats>,
    stop: Arc<AtomicBool>,
    profiler: Option<Arc<LatencyProfiler>>,
) -> Result<MediaWorkers, HostError> {
    let queue = Arc::new(VideoQueue::new_with_drop_acks(
        config.queue_bytes,
        config.ack_mode == AckMode::DecodeStart,
    ));
    let (audio_tx, audio_rx) = sync_channel::<Vec<u8>>(16);
    let MediaDecoders {
        video: video_decoder,
        audio: audio_decoder,
    } = decoders;
    let (video_dump, audio_dump) = match dumps {
        Some(d) => (Some(d.video), Some(d.audio)),
        None => (None, None),
    };

    // Null decoders are count/dump-only diagnostics: never open sinks for them
    // (NullVideoDecoder emits empty frames and would spam publish errors).
    let sinks_enabled = config.decoder != DecoderKind::Null;
    if !sinks_enabled
        && (config.video_sink != VideoSinkMode::None
            || config.audio_output != AudioOutputMode::None)
    {
        eprintln!(
            "[host] --decoder null is count/dump-only: video-sink and audio-output are disabled"
        );
    }

    // Optional shared-memory NV12 frame sink + decoded-frame queue worker.
    let mut video_sink_name = None;
    let mut video_sink_worker: Option<VideoSinkWorker> = None;
    let mut decoded_queue: Option<Arc<DecodedFrameQueue>> = None;
    if sinks_enabled && config.video_sink == VideoSinkMode::Shm {
        match ShmFramePublisher::create(&config.shm_name, width, height) {
            Ok(publisher) => {
                let frame_queue = Arc::new(DecodedFrameQueue::new(DECODED_FRAME_QUEUE_CAPACITY));
                let sink_queue = Arc::clone(&frame_queue);
                let sink_stats = Arc::clone(&stats);
                let sink_name = config.shm_name.clone();
                let cross_dir = cross_session_shm_dir();
                let preview_name = if config.stdin_control {
                    Some(DEFAULT_PREVIEW_SHM_NAME.to_owned())
                } else {
                    None
                };
                let sink_profiler = profiler.as_ref().map(Arc::clone);
                match thread::Builder::new()
                    .name("phone-webcam-video-sink".to_owned())
                    .spawn(move || {
                        video_sink_loop(
                            sink_queue,
                            publisher,
                            sink_name,
                            sink_stats,
                            cross_dir,
                            preview_name,
                            sink_profiler,
                        );
                    }) {
                    Ok(join) => {
                        println!(
                            "[video-sink] shm name=\"{}\" {}x{} NV12 triple-buffered",
                            config.shm_name, width, height
                        );
                        #[cfg(target_os = "macos")]
                        let camera_feed = start_camera_feed(&config.shm_name);
                        video_sink_worker = Some(VideoSinkWorker {
                            queue: Arc::clone(&frame_queue),
                            join: Some(join),
                            #[cfg(target_os = "macos")]
                            camera_feed,
                        });
                        decoded_queue = Some(frame_queue);
                        video_sink_name = Some(config.shm_name.clone());
                    }
                    Err(e) => {
                        eprintln!("[video-sink] disabled: failed to spawn sink thread: {e}");
                    }
                }
            }
            Err(e) => eprintln!("[video-sink] disabled: {e}"),
        }
    }

    // Optional audio output sink (cpal), only when audio is expected.
    let mut audio_output: Option<AudioOutput> = None;
    let mut audio_open_error: Option<String> = None;
    let mut pcm_queue: Option<PcmQueue> = None;
    #[cfg(windows)]
    let mut sar_endpoint: Option<SarEndpoint> = None;
    #[cfg(windows)]
    let mut sar_queue: Option<PcmQueue> = None;
    if sinks_enabled && audio_expected {
        let selection = match &config.audio_output {
            AudioOutputMode::None => None,
            AudioOutputMode::Default => Some(AudioSelection::Default),
            AudioOutputMode::Device(name) => Some(AudioSelection::DeviceName(name.clone())),
        };
        if let Some(selection) = selection {
            match AudioOutput::start(
                &selection,
                DEFAULT_AUDIO_BUFFER_SAMPLES,
                DriftConfig::default(),
            ) {
                Ok(output) => {
                    println!(
                        "[audio-output] device=\"{}\" format={} rate={} channels={}",
                        output.device_name(),
                        output.sample_format(),
                        output.sample_rate(),
                        output.channels()
                    );
                    if output.is_microphone_capable() {
                        if let Some(capture) = output.microphone_capture() {
                            println!(
                                "[audio-output] microphone route: choose \"{capture}\" as the microphone in your meeting app"
                            );
                        }
                    } else if let Ok(devices) = phone_as_webcam_sinks::list_output_devices() {
                        if let Some(device) = devices.iter().find(|d| d.microphone_capable) {
                            println!(
                                "[audio-output] tip: \"{}\" is a microphone route (meeting-app microphone: \"{}\"); pass --audio-output \"{}\" to use the phone as a microphone",
                                device.name,
                                device.microphone_capture.as_deref().unwrap_or("capture endpoint"),
                                device.name
                            );
                        }
                    }
                    pcm_queue = Some(output.queue());
                    audio_output = Some(output);
                }
                Err(e) => {
                    eprintln!("[audio-output] disabled: {e}");
                    audio_open_error = Some(e.to_string());
                }
            }
        }
    }

    // Windows virtual microphone: create a per-device clean-room SAR endpoint
    // (FR-005A) feeding decoded 48 kHz mono PCM. This is independent of the
    // cpal speaker output; no VB-Cable/Option A fallback is used.
    #[cfg(windows)]
    if sinks_enabled && audio_expected && config.audio_output != AudioOutputMode::None {
        let queue = PcmQueue::new(9_600);
        let sar_config = SarEndpointConfig::for_device(device_name, device_identity.as_bytes(), 0);
        match SarEndpoint::start(sar_config, queue.clone()) {
            Ok(endpoint) => {
                let endpoint_name = phone_as_webcam_sinks::sar_display_name(device_name);
                println!("[audio-sar] endpoint=\"{endpoint_name}\" (Synchronous Audio Router)");
                println!(
                    "[audio-sar] microphone route: choose \"{endpoint_name}\" as the microphone in your meeting app"
                );
                sar_queue = Some(queue);
                sar_endpoint = Some(endpoint);
            }
            Err(e) => {
                eprintln!("[audio-sar] disabled: {e}");
                if audio_open_error.is_none() {
                    audio_open_error = Some(format!("SAR virtual microphone: {e}"));
                }
            }
        }
    }

    let vq = Arc::clone(&queue);
    let vtx = tx.clone();
    let vstats = Arc::clone(&stats);
    let ack_mode = config.ack_mode;
    let video_profiler = profiler.as_ref().map(Arc::clone);
    let video_join = match thread::Builder::new()
        .name("phone-webcam-video".to_owned())
        .spawn(move || -> Result<(), String> {
            video_worker(
                vq,
                vtx,
                ack_mode,
                codec,
                video_decoder,
                video_dump,
                vstats,
                decoded_queue,
                preview,
                video_profiler,
            )
        }) {
        Ok(join) => join,
        Err(e) => {
            if let Some(sink) = video_sink_worker.take() {
                let _ = sink.finish();
            }
            drop(audio_output);
            return Err(HostError::Io(e));
        }
    };

    // Optional cross-session PCM mirror for the native virtual-microphone
    // driver (sinks/win-vmic). It only activates when the installer has
    // created the ProgramData audio directory or the env override is set.
    let mut audio_shm = None;
    if sinks_enabled && audio_expected {
        if let Some(dir) = audio_shm_dir() {
            match AudioShmPublisher::create(&dir, DEFAULT_AUDIO_RING_CAPACITY_FRAMES) {
                Ok(publisher) => {
                    println!(
                        "[audio-vmic] shm dir=\"{}\" backing=\"{}\"",
                        dir.display(),
                        publisher.backing_path().display()
                    );
                    audio_shm = Some(publisher);
                }
                Err(e) => eprintln!("[audio-vmic] disabled: {e}"),
            }
        }
    }

    // macOS virtual microphone: publish decoded 48 kHz mono PCM into the
    // PhoneAsWebcamMic HAL plug-in's shared-memory ring (attaches lazily when the
    // plug-in is installed and coreaudiod has created the segment).
    #[cfg(target_os = "macos")]
    let mac_audio = if sinks_enabled && audio_expected {
        Some(MacAudioPublisher::new(0))
    } else {
        None
    };

    let atx = stats;
    let astop = stop;
    let audio_spawn = thread::Builder::new()
        .name("phone-webcam-audio".to_owned())
        .spawn(move || -> Result<(), String> {
            audio_worker(
                audio_rx,
                audio_decoder,
                audio_dump,
                atx,
                astop,
                pcm_queue,
                #[cfg(windows)]
                sar_queue,
                audio_shm,
                #[cfg(target_os = "macos")]
                mac_audio,
            )
        });
    let audio_join = match audio_spawn {
        Ok(join) => join,
        Err(e) => {
            queue.close();
            drop(audio_tx);
            let _ = video_join.join();
            if let Some(sink) = video_sink_worker.take() {
                let _ = sink.finish();
            }
            drop(audio_output);
            return Err(HostError::Io(e));
        }
    };

    Ok(MediaWorkers {
        queue,
        audio_tx: Some(audio_tx),
        video_join: Some(video_join),
        audio_join: Some(audio_join),
        video_sink: video_sink_worker,
        audio_output,
        audio_open_error,
        video_sink_name,
        #[cfg(windows)]
        sar_endpoint,
    })
}

fn deliver_decoded_frames(
    frames: Vec<DecodedVideoFrame>,
    sink: Option<&Arc<DecodedFrameQueue>>,
    stats: &Stats,
    mut latency: Option<&mut LatencyLocal>,
) {
    let Some(sink) = sink else {
        return;
    };
    for mut frame in frames {
        if let Some(trace) = frame.trace.as_mut() {
            trace.handoff_at = Some(Instant::now());
        }
        let trace = frame.trace;
        if !sink.try_push(frame) {
            Stats::inc(&stats.video_dropped_sink);
            continue;
        }
        if let (Some(local), Some(trace)) = (latency.as_deref_mut(), trace) {
            if let (Some(handoff_at), Some(decode_done_at)) =
                (trace.handoff_at, trace.decode_done_at)
            {
                local.record_stage(
                    VideoStage::DecodeToHandoff,
                    handoff_at.saturating_duration_since(decode_done_at),
                );
            }
        }
    }
}

fn video_sink_loop(
    queue: Arc<DecodedFrameQueue>,
    publisher: ShmFramePublisher,
    shm_name: String,
    stats: Arc<Stats>,
    cross_dir: Option<PathBuf>,
    preview_name: Option<String>,
    profiler: Option<Arc<LatencyProfiler>>,
) {
    let mut latency = LatencyThread::new(profiler);
    let initial_width = publisher.width();
    let initial_height = publisher.height();
    let mut publisher = Some(publisher);
    let mut cross_publisher = None;
    let mut preview_publisher = preview_name.as_deref().and_then(|name| {
        match ShmFramePublisher::create(name, initial_width, initial_height) {
            Ok(publisher) => {
                println!(
                    "[video-sink] preview shm name=\"{name}\" {initial_width}x{initial_height} NV12"
                );
                Some(publisher)
            }
            Err(e) => {
                eprintln!("[video-sink] preview shm disabled: {e}");
                None
            }
        }
    });
    if let Some(dir) = cross_dir.as_deref() {
        match CrossSessionShmPublisher::create(dir, &shm_name, initial_width, initial_height) {
            Ok(cross) => {
                println!(
                    "[video-sink] cross-session mirror name=\"{shm_name}\" dir=\"{}\" {}x{} NV12",
                    dir.display(),
                    cross.width(),
                    cross.height()
                );
                cross_publisher = Some(cross);
            }
            Err(e) => eprintln!(
                "[video-sink] cross-session mirror disabled (Media Foundation virtual camera will show black): {e}"
            ),
        }
    }
    let mut error_log = ErrorLog::default();
    while let Some(frame) = queue.pop(Duration::from_millis(100)) {
        let profiling = latency.is_enabled();
        let sink_pop_at = if profiling {
            Some(Instant::now())
        } else {
            None
        };
        let trace = if profiling { frame.trace } else { None };
        if frame.format != PixelFormat::Nv12 {
            Stats::inc(&stats.video_publish_errors);
            error_log.log("[video-sink]", "non-NV12 frame rejected");
            continue;
        }
        let needs_resize = publisher
            .as_ref()
            .is_none_or(|p| p.width() != frame.width || p.height() != frame.height);
        if needs_resize {
            // Mid-stream format/epoch change with a new resolution: drop the
            // old mapping (releasing its backing name) and recreate it for the
            // new geometry. Consumers reopen the mapping when geometry changes.
            publisher = None;
            match ShmFramePublisher::create(&shm_name, frame.width, frame.height) {
                Ok(new_publisher) => {
                    println!(
                        "[video-sink] resized shm name=\"{shm_name}\" {}x{} NV12",
                        frame.width, frame.height
                    );
                    Stats::inc(&stats.video_sink_resizes);
                    publisher = Some(new_publisher);
                    if let Some(dir) = cross_dir.as_deref() {
                        cross_publisher = None;
                        match CrossSessionShmPublisher::create(
                            dir,
                            &shm_name,
                            frame.width,
                            frame.height,
                        ) {
                            Ok(cross) => {
                                println!(
                                    "[video-sink] cross-session mirror resized name=\"{shm_name}\" {}x{} NV12",
                                    cross.width(),
                                    cross.height()
                                );
                                cross_publisher = Some(cross);
                            }
                            Err(e) => error_log.log(
                                "[video-sink]",
                                &format!(
                                    "cross-session mirror resize to {}x{} failed: {e}",
                                    frame.width, frame.height
                                ),
                            ),
                        }
                    }
                }
                Err(e) => {
                    cross_publisher = None;
                    Stats::inc(&stats.video_publish_errors);
                    error_log.log(
                        "[video-sink]",
                        &format!("resize to {}x{} failed: {e}", frame.width, frame.height),
                    );
                    continue;
                }
            }
            if let Some(name) = preview_name.as_deref() {
                preview_publisher = None;
                match ShmFramePublisher::create(name, frame.width, frame.height) {
                    Ok(preview) => {
                        println!(
                            "[video-sink] preview shm resized name=\"{name}\" {}x{} NV12",
                            frame.width, frame.height
                        );
                        preview_publisher = Some(preview);
                    }
                    Err(e) => {
                        error_log.log("[video-sink]", &format!("preview shm resize failed: {e}"));
                    }
                }
            }
        }
        let Some(publisher) = publisher.as_mut() else {
            continue;
        };
        let mut main_published = false;
        match publisher.publish_nv12(&frame.data) {
            Ok(_) => {
                Stats::inc(&stats.video_published);
                main_published = true;
                if profiling {
                    latency.record_first_published_now();
                }
            }
            Err(e) => {
                Stats::inc(&stats.video_publish_errors);
                error_log.log("[video-sink]", &format!("publish failed: {e}"));
            }
        }
        if let Some(preview) = preview_publisher.as_mut() {
            if let Err(e) = preview.publish_nv12(&frame.data) {
                error_log.log("[video-sink]", &format!("preview shm publish failed: {e}"));
            }
        }
        if let Some(cross) = cross_publisher.as_mut() {
            if let Err(e) = cross.publish_nv12(&frame.data) {
                error_log.log(
                    "[video-sink]",
                    &format!("cross-session mirror publish failed: {e}"),
                );
            }
        }
        if let Some(sink_pop_at) = sink_pop_at {
            let sink_done = Instant::now();
            if main_published {
                if let Some(trace) = trace {
                    if let Some(handoff_at) = trace.handoff_at {
                        latency.record_stage(
                            VideoStage::SinkWait,
                            sink_pop_at.saturating_duration_since(handoff_at),
                        );
                        latency.record_stage(
                            VideoStage::Publish,
                            sink_done.saturating_duration_since(sink_pop_at),
                        );
                        latency.record_stage(
                            VideoStage::RxToPublish,
                            sink_done.saturating_duration_since(trace.rx_at),
                        );
                    }
                }
            }
        }
    }
    latency.merge_now();
    error_log.finish("[video-sink]");
}

/// Rate-limit repeated worker decode errors to one printed line per second
/// (protects stderr from corruption storms, e.g. 50 bad Opus packets/s).
#[derive(Default)]
struct ErrorLog {
    last: Option<Instant>,
    suppressed: u64,
}

impl ErrorLog {
    const INTERVAL: Duration = Duration::from_secs(1);

    fn log(&mut self, tag: &str, message: &str) {
        let now = Instant::now();
        if let Some(last) = self.last {
            if now.saturating_duration_since(last) < Self::INTERVAL {
                self.suppressed = self.suppressed.saturating_add(1);
                return;
            }
        }
        self.emit(tag, Some(message));
        self.last = Some(now);
    }

    fn emit(&mut self, tag: &str, message: Option<&str>) {
        if self.suppressed > 0 {
            match message {
                Some(message) => eprintln!(
                    "{tag} {message} ({} additional error(s) suppressed)",
                    self.suppressed
                ),
                None => eprintln!("{tag} {} additional error(s) suppressed", self.suppressed),
            }
            self.suppressed = 0;
        } else if let Some(message) = message {
            eprintln!("{tag} {message}");
        }
    }

    fn finish(&mut self, tag: &str) {
        self.emit(tag, None);
    }
}

#[allow(clippy::too_many_arguments)]
fn control_loop(
    command_rx: std::sync::mpsc::Receiver<ui::ControlCommand>,
    tx: TxHandle,
    queue: Arc<VideoQueue>,
    state: Option<Arc<Mutex<ui::UiSnapshot>>>,
    stop: Arc<AtomicBool>,
    user_stop: Arc<AtomicBool>,
    codec: Codec,
    audio_enable: bool,
) {
    while !stop.load(Ordering::Relaxed) {
        match command_rx.recv_timeout(Duration::from_millis(100)) {
            Ok(ui::ControlCommand::Stop) => {
                user_stop.store(true, Ordering::Relaxed);
                break;
            }
            Ok(command) => {
                let format_change = match &command {
                    ui::ControlCommand::ChangeFormat { width, height, fps } => {
                        Some((*width, *height, *fps))
                    }
                    _ => None,
                };
                match ui::encode_command(command, codec, audio_enable) {
                    Ok((frame, what)) => {
                        if tx.send(frame) {
                            if format_change.is_some() {
                                let _ = queue.request_epoch_reset();
                            }
                            if let Some((width, height, fps)) = format_change {
                                if let Ok(selection) =
                                    FormatSelect::new(audio_enable, codec, width, height, fps)
                                {
                                    ui::update_state(state.as_ref(), |snapshot| {
                                        snapshot.selected = Some(SelectedFormat { selection });
                                    });
                                }
                            }
                        } else {
                            ui::update_state(state.as_ref(), |snapshot| {
                                snapshot.last_error =
                                    Some(format!("failed to send {what} command"));
                            });
                        }
                    }
                    Err(error) => {
                        ui::update_state(state.as_ref(), |snapshot| {
                            snapshot.last_error = Some(error);
                        });
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn send_decode_ack(
    tx: &TxHandle,
    tracker: &mut AckTracker,
    stats: &Stats,
    echo_ts: f32,
) -> Result<bool, String> {
    let ack = tracker.prepare(echo_ts);
    let frame = ack
        .to_frame()
        .map_err(|e| format!("encode 0x09 failed: {e}"))?;
    if !tx.send(frame) {
        return Ok(false);
    }
    Stats::inc(&stats.acks_sent);
    tracker.record_ack_sent(Instant::now());
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
fn video_worker(
    queue: Arc<VideoQueue>,
    tx: TxHandle,
    ack_mode: AckMode,
    codec: Codec,
    mut decoder: Box<dyn VideoDecoder>,
    mut dump: Option<BufWriter<File>>,
    stats: Arc<Stats>,
    decoded_sink: Option<Arc<DecodedFrameQueue>>,
    preview: Option<PreviewHub>,
    profiler: Option<Arc<LatencyProfiler>>,
) -> Result<(), String> {
    let mut latency = LatencyThread::new(profiler);
    let mut frame_epoch: u64 = 0;
    let mut tracker = AckTracker::new();
    let mut cached = ParamSets::default();
    let mut first_idr_seen = false;
    let mut reset_before_next_idr = false;
    let mut last_vcl_pts: Option<f32> = None;
    let mut error_log = ErrorLog::default();

    loop {
        let Some(item) = queue.pop(Duration::from_millis(100)) else {
            if queue.is_closed() {
                break;
            }
            continue;
        };
        match item {
            VideoQueueItem::Reset => {
                reset_before_next_idr = true;
            }
            VideoQueueItem::DropAck { pts_seconds } => {
                reset_before_next_idr = true;
                if ack_mode == AckMode::DecodeStart {
                    if !send_decode_ack(&tx, &mut tracker, &stats, pts_seconds)? {
                        break;
                    }
                    Stats::inc(&stats.video_dropped_acks);
                }
            }
            VideoQueueItem::Frame(mut chunk) => {
                if latency.is_enabled() {
                    if let Some(trace) = chunk.trace.as_mut() {
                        trace.dequeued_at = Instant::now();
                    }
                }
                Stats::inc(&stats.video_processed);
                let info = chunk.info;
                let pts_seconds = chunk.pts_seconds;
                let mut trace = chunk.trace;
                if info.kind == AccessUnitKind::ConfigOnly {
                    let incoming = extract_param_sets(codec, &chunk.data);
                    if first_idr_seen && !reset_before_next_idr && cached.differs_from(&incoming) {
                        // New SPS/PPS/VPS mid-stream implies a new encoder epoch
                        // (e.g., phone-side format/orientation change).
                        reset_before_next_idr = true;
                        Stats::inc(&stats.video_epoch_resets);
                        println!(
                            "[video] stream epoch change (parameter sets); waiting for next IDR"
                        );
                    }
                    cached.merge(incoming);
                    continue;
                }
                let incoming_param_sets = if info.has_param_sets {
                    Some(extract_param_sets(codec, &chunk.data))
                } else {
                    None
                };
                let param_changed = incoming_param_sets
                    .as_ref()
                    .is_some_and(|incoming| cached.differs_from(incoming));
                if let Some(incoming) = incoming_param_sets {
                    cached.merge(incoming);
                }
                let pts_backward =
                    matches!(info.kind, AccessUnitKind::Idr | AccessUnitKind::NonIdr)
                        && first_idr_seen
                        && last_vcl_pts.is_some_and(|last| pts_seconds + 0.25 < last);
                let epoch_break =
                    first_idr_seen && !reset_before_next_idr && (param_changed || pts_backward);
                if epoch_break {
                    Stats::inc(&stats.video_epoch_resets);
                    let reason = if param_changed {
                        "parameter sets"
                    } else {
                        "timestamp reset"
                    };
                    if info.kind == AccessUnitKind::Idr {
                        println!(
                            "[video] stream epoch change ({reason}); resetting decoder at IDR pts={pts_seconds:.3}"
                        );
                    } else {
                        println!(
                            "[video] stream epoch change ({reason}); waiting for next IDR pts={pts_seconds:.3}"
                        );
                    }
                }
                if info.kind == AccessUnitKind::Other {
                    Stats::inc(&stats.video_skipped);
                    if ack_mode == AckMode::DecodeStart {
                        if !send_decode_ack(&tx, &mut tracker, &stats, pts_seconds)? {
                            break;
                        }
                        Stats::inc(&stats.video_dropped_acks);
                    }
                    continue;
                }
                if info.kind == AccessUnitKind::NonIdr
                    && (!first_idr_seen || reset_before_next_idr || epoch_break)
                {
                    // Wait for the next IDR; do not set the reset flag when we
                    // are merely before the first IDR (nothing to reset yet).
                    if epoch_break {
                        reset_before_next_idr = true;
                    }
                    Stats::inc(&stats.video_skipped);
                    if ack_mode == AckMode::DecodeStart {
                        if !send_decode_ack(&tx, &mut tracker, &stats, pts_seconds)? {
                            break;
                        }
                        Stats::inc(&stats.video_dropped_acks);
                    }
                    continue;
                }
                let mut unit_data = chunk.data;
                if info.kind == AccessUnitKind::Idr {
                    let prefix = cached.prefix_for(codec, &info);
                    if !prefix.is_empty() {
                        let mut combined = Vec::with_capacity(prefix.len() + unit_data.len());
                        combined.extend_from_slice(&prefix);
                        combined.extend_from_slice(&unit_data);
                        unit_data = combined;
                    }
                    if reset_before_next_idr || epoch_break {
                        decoder.reset();
                        reset_before_next_idr = false;
                        if first_idr_seen {
                            frame_epoch = frame_epoch.saturating_add(1);
                        }
                    }
                    if !first_idr_seen {
                        frame_epoch = frame_epoch.max(1);
                    }
                }

                if let Some(file) = dump.as_mut() {
                    file.write_all(&unit_data)
                        .map_err(|e| format!("video dump write failed: {e}"))?;
                }

                if ack_mode == AckMode::DecodeStart
                    && !send_decode_ack(&tx, &mut tracker, &stats, pts_seconds)?
                {
                    break;
                }

                if latency.is_enabled() {
                    if let Some(trace) = trace.as_mut() {
                        trace.decode_started_at = Instant::now();
                        trace.epoch = frame_epoch;
                    }
                }
                let unit = EncodedVideoUnit {
                    pts_seconds: chunk.pts_seconds,
                    data: unit_data,
                    received_at: chunk.received_at,
                    trace,
                };
                match decoder.decode(codec, &unit) {
                    Ok(mut frames) => {
                        if info.kind == AccessUnitKind::Idr {
                            first_idr_seen = true;
                        }
                        if matches!(info.kind, AccessUnitKind::Idr | AccessUnitKind::NonIdr) {
                            last_vcl_pts = Some(pts_seconds);
                        }
                        let decode_done = if latency.is_enabled() {
                            Some(Instant::now())
                        } else {
                            None
                        };
                        if let Some(decode_done) = decode_done {
                            if !frames.is_empty() {
                                latency.record_first_decoded(decode_done);
                            }
                            for frame in &mut frames {
                                if let Some(mut trace) = frame.trace {
                                    trace.decode_done_at = Some(decode_done);
                                    latency.record_stage(
                                        VideoStage::RxToEnqueue,
                                        trace.enqueued_at.saturating_duration_since(trace.rx_at),
                                    );
                                    latency.record_stage(
                                        VideoStage::QueueWait,
                                        trace
                                            .dequeued_at
                                            .saturating_duration_since(trace.enqueued_at),
                                    );
                                    latency.record_stage(
                                        VideoStage::WorkerPrep,
                                        trace
                                            .decode_started_at
                                            .saturating_duration_since(trace.dequeued_at),
                                    );
                                    latency.record_stage(
                                        VideoStage::Decode,
                                        decode_done
                                            .saturating_duration_since(trace.decode_started_at),
                                    );
                                    latency.record_stage(
                                        VideoStage::RxToDecode,
                                        decode_done.saturating_duration_since(trace.rx_at),
                                    );
                                    latency.record_epoch(trace.epoch);
                                    frame.trace = Some(trace);
                                } else {
                                    latency.record_untraced_output();
                                }
                            }
                        }
                        if !frames.is_empty() {
                            let render_start = Instant::now();
                            Stats::add(&stats.video_decoded, frames.len() as u64);
                            if let Some(preview) = &preview {
                                for frame in &frames {
                                    preview.publish(frame);
                                }
                            }
                            deliver_decoded_frames(
                                frames,
                                decoded_sink.as_ref(),
                                &stats,
                                latency.local_mut(),
                            );
                            let render_end = Instant::now();
                            tracker.record_frame_timing(render_start, render_end);
                        }
                    }
                    Err(e) => {
                        Stats::inc(&stats.video_decode_errors);
                        reset_before_next_idr = true;
                        error_log.log("[video]", &format!("decode error: {e}"));
                    }
                }
            }
        }
    }
    // Flushing a decoder that errored (or never decoded an IDR) can invent
    // corrupt output; only flush a healthy, initialized decoder at teardown.
    if first_idr_seen && !reset_before_next_idr {
        match decoder.flush() {
            Ok(mut frames) if !frames.is_empty() => {
                for frame in &mut frames {
                    frame.trace = None;
                }
                Stats::add(&stats.video_decoded, frames.len() as u64);
                if let Some(preview) = &preview {
                    for frame in &frames {
                        preview.publish(frame);
                    }
                }
                deliver_decoded_frames(frames, decoded_sink.as_ref(), &stats, None);
            }
            Ok(_) => {}
            Err(e) => {
                Stats::inc(&stats.video_decode_errors);
                error_log.log("[video]", &format!("flush error: {e}"));
            }
        }
    }
    latency.merge_now();
    error_log.finish("[video]");
    if let Some(mut file) = dump {
        file.flush()
            .map_err(|e| format!("video dump flush failed: {e}"))?;
    }
    Ok(())
}

fn audio_worker(
    rx: std::sync::mpsc::Receiver<Vec<u8>>,
    mut decoder: Box<dyn AudioDecoder>,
    mut dump: Option<BufWriter<File>>,
    stats: Arc<Stats>,
    stop: Arc<AtomicBool>,
    pcm_queue: Option<PcmQueue>,
    #[cfg(windows)] sar_queue: Option<PcmQueue>,
    mut audio_shm: Option<AudioShmPublisher>,
    #[cfg(target_os = "macos")] mut mac_audio: Option<MacAudioPublisher>,
) -> Result<(), String> {
    let mut error_log = ErrorLog::default();
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(opus) => {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                Stats::inc(&stats.audio_processed);
                Stats::add(&stats.audio_bytes, opus.len() as u64);
                if opus.is_empty() {
                    Stats::inc(&stats.audio_decode_errors);
                    error_log.log("[audio]", "decode error: empty Opus packet");
                    continue;
                }
                if let Some(file) = dump.as_mut() {
                    let len = u32::try_from(opus.len())
                        .map_err(|_| "Opus packet too large".to_owned())?;
                    file.write_all(&len.to_le_bytes())
                        .map_err(|e| format!("audio dump write failed: {e}"))?;
                    file.write_all(&opus)
                        .map_err(|e| format!("audio dump write failed: {e}"))?;
                }
                match decoder.decode(&opus) {
                    Ok(pcm) => {
                        Stats::inc(&stats.audio_decoded);
                        Stats::add(&stats.audio_samples, pcm.len() as u64);
                        if let Some(queue) = &pcm_queue {
                            let _ = queue.push_samples(&pcm);
                        }
                        #[cfg(windows)]
                        if let Some(queue) = &sar_queue {
                            let _ = queue.push_samples(&pcm);
                        }
                        if let Some(shm) = audio_shm.as_mut() {
                            if let Err(e) = shm.write_pcm(&pcm) {
                                error_log.log("[audio-vmic]", &format!("publish failed: {e}"));
                            }
                        }
                        #[cfg(target_os = "macos")]
                        if let Some(shm) = mac_audio.as_mut() {
                            shm.write_pcm(&pcm);
                        }
                    }
                    Err(e) => {
                        Stats::inc(&stats.audio_decode_errors);
                        error_log.log("[audio]", &format!("decode error: {e}"));
                    }
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    error_log.finish("[audio]");
    if let Some(mut file) = dump {
        file.flush()
            .map_err(|e| format!("audio dump flush failed: {e}"))?;
    }
    Ok(())
}

/// Print available audio output devices (for `--audio-output` selection).
pub fn run_audio_devices() -> Result<(), HostError> {
    let devices = phone_as_webcam_sinks::list_output_devices()
        .map_err(|e| HostError::Protocol(format!("failed to enumerate audio devices: {e}")))?;
    if devices.is_empty() {
        println!("[audio] no output devices found");
        return Ok(());
    }
    println!("[audio] {} output device(s):", devices.len());
    let mut has_microphone_target = false;
    for device in &devices {
        let default_marker = if device.is_default { " [default]" } else { "" };
        let microphone_marker = if device.microphone_capable {
            has_microphone_target = true;
            " [microphone]"
        } else {
            ""
        };
        println!(
            "  [{}] {}{}{} {} {}ch {}Hz",
            device.index,
            device.name,
            default_marker,
            microphone_marker,
            device.sample_format,
            device.channels,
            device.sample_rate
        );
        if let Some(capture) = device.microphone_capture.as_deref() {
            println!("      meeting-app microphone: {capture}");
        }
    }
    if let Some(device) = devices
        .iter()
        .find(|device| device.is_default && device.microphone_capable)
    {
        println!(
            "[audio] warning: \"{}\" is both a microphone route and your Windows default playback device. Set speakers/headphones as the default so other apps do not play into the microphone route.",
            device.name
        );
    }
    if has_microphone_target {
        println!(
            "[audio] [microphone] marks a virtual-audio-cable render endpoint. Use one with --audio-output \"<name or substring>\" (for example --audio-output \"phone as webcam playback\" or \"CABLE Input\"), then choose its paired capture endpoint (for example phone as webcam microphone) as the microphone in your meeting app. Secure Boot stays on."
        );
    } else {
        println!(
            "[audio] no virtual audio cable output found; install a Windows-signed virtual audio cable (for example VB-Cable via the P.A.W. Windows setup, VoiceMeeter or Virtual Audio Cable), then rerun audio-devices. Secure Boot stays on."
        );
    }
    Ok(())
}

/// Run one direct-TCP host session using the decoder selected in `config`.
pub fn run_session(config: &HostConfig) -> Result<RunSummary, HostError> {
    let factory = match config.decoder {
        DecoderKind::Native => native_factory_with_mode(config.video_decoder),
        DecoderKind::Null => null_factory(),
    };
    if config.stdin_control {
        return run_session_with_stdin_control(config, factory);
    }
    run_session_with_factory(config, factory)
}

/// Run a session with the line-based stdin control channel and JSON `[status]`
/// updates used by the native macOS front-end.
fn run_session_with_stdin_control(
    config: &HostConfig,
    factory: Arc<dyn DecoderFactory>,
) -> Result<RunSummary, HostError> {
    let (handle, runtime) = crate::ui::new_ui_session(config.connect.clone());
    let stdin_handle = handle.clone();
    let _stdin_thread = thread::Builder::new()
        .name("phone-webcam-stdin".to_owned())
        .spawn(move || {
            let stdin = std::io::stdin();
            let mut locked = stdin.lock();
            let mut line = String::new();
            loop {
                line.clear();
                match locked.read_line(&mut line) {
                    Ok(0) | Err(_) => {
                        // Parent closed stdin (app quit/crash): stop cleanly.
                        let _ = stdin_handle.send(ui::ControlCommand::Stop);
                        break;
                    }
                    Ok(_) => match parse_stdin_command(&line) {
                        Ok(Some(command)) => {
                            if handle_send_error(&stdin_handle, command).is_err() {
                                break;
                            }
                        }
                        Ok(None) => {}
                        Err(error) => eprintln!("[stdin-control] {error}"),
                    },
                }
            }
        });
    let status_stop = Arc::new(AtomicBool::new(false));
    let status_handle = handle;
    let status_stop_thread = Arc::clone(&status_stop);
    let status_thread = thread::Builder::new()
        .name("phone-webcam-status".to_owned())
        .spawn(move || {
            let mut last = String::new();
            while !status_stop_thread.load(Ordering::Relaxed) {
                let snapshot = status_handle.snapshot();
                let line = status_json(&snapshot);
                if line != last {
                    println!("[status] {line}");
                    let _ = std::io::stdout().flush();
                    last = line;
                }
                thread::sleep(Duration::from_millis(100));
            }
            let snapshot = status_handle.snapshot();
            println!("[status] {}", status_json(&snapshot));
            let _ = std::io::stdout().flush();
        });
    let result = run_session_ui_with_factory(config, factory, runtime);
    status_stop.store(true, Ordering::Relaxed);
    if let Ok(join) = status_thread {
        let _ = join.join();
    }
    result
}

fn handle_send_error(
    handle: &crate::ui::UiHandle,
    command: ui::ControlCommand,
) -> Result<(), String> {
    handle.send(command)
}

fn parse_stdin_command(line: &str) -> Result<Option<ui::ControlCommand>, String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return Ok(None);
    }
    let mut parts = trimmed.split_whitespace();
    let command = parts.next().unwrap_or_default();
    let parse_uint_arg =
        |parts: &mut std::str::SplitWhitespace<'_>, name: &str| -> Result<u32, String> {
            parts
                .next()
                .ok_or_else(|| format!("{command}: missing {name}"))?
                .parse::<u32>()
                .map_err(|_| format!("{command}: invalid {name}"))
        };
    let parse_float_arg =
        |parts: &mut std::str::SplitWhitespace<'_>, name: &str| -> Result<f32, String> {
            parts
                .next()
                .ok_or_else(|| format!("{command}: missing {name}"))?
                .parse::<f32>()
                .map_err(|_| format!("{command}: invalid {name}"))
        };
    match command {
        "button" => {
            let id = parse_uint_arg(&mut parts, "button id")?;
            let value = parts
                .next()
                .ok_or_else(|| "button: missing value".to_owned())?
                .parse::<i32>()
                .map_err(|_| "button: invalid value".to_owned())?;
            Ok(Some(ui::ControlCommand::Button { button: id, value }))
        }
        "focus_point" => {
            let x = parse_float_arg(&mut parts, "x")?;
            let y = parse_float_arg(&mut parts, "y")?;
            let af = parse_uint_arg(&mut parts, "af")?;
            let action = FocusAction::from_raw(af)
                .ok_or_else(|| format!("focus_point: af must be 0 or 1, got {af}"))?;
            Ok(Some(ui::ControlCommand::FocusPoint { x, y, action }))
        }
        "focus_distance" => {
            let flags = parse_uint_arg(&mut parts, "flags")?;
            let distance = parse_float_arg(&mut parts, "distance")?;
            Ok(Some(ui::ControlCommand::FocusDistance { flags, distance }))
        }
        "format" => {
            let width = parse_uint_arg(&mut parts, "width")?;
            let height = parse_uint_arg(&mut parts, "height")?;
            let fps = parse_float_arg(&mut parts, "fps")?;
            Ok(Some(ui::ControlCommand::ChangeFormat {
                width,
                height,
                fps,
            }))
        }
        "stop" => Ok(Some(ui::ControlCommand::Stop)),
        other => Err(format!("unknown command '{other}'")),
    }
}

fn json_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn json_string(value: &str) -> String {
    format!("\"{}\"", json_escape(value))
}

fn json_optional_string(value: Option<&str>) -> String {
    value.map_or_else(|| "null".to_owned(), json_string)
}

fn status_json(snapshot: &ui::UiSnapshot) -> String {
    let phase = match snapshot.phase {
        UiPhase::Idle => "idle",
        UiPhase::Connecting => "connecting",
        UiPhase::Connected => "connected",
        UiPhase::Streaming => "streaming",
        UiPhase::Ended => "ended",
        UiPhase::Error => "error",
    };
    let selected = snapshot.selected.as_ref().map(|selected| {
        format!(
            "{}x{}@{}",
            selected.selection.width, selected.selection.height, selected.selection.fps
        )
    });
    let codec = snapshot
        .selected
        .as_ref()
        .map(|selected| match selected.selection.codec {
            Codec::H264 => "h264",
            Codec::Hevc => "hevc",
        });
    let battery = snapshot
        .phone_battery
        .map_or_else(|| "null".to_owned(), |b| b.percent().to_string());
    let mic = snapshot
        .phone_mic_echo
        .map_or_else(|| "null".to_owned(), |on| on.to_string());
    let audio_available = snapshot
        .format_audio_available
        .map_or_else(|| "null".to_owned(), |on| on.to_string());
    let error = snapshot
        .last_error
        .as_deref()
        .or(snapshot.audio_open_error.as_deref());
    format!(
        "{{\"phase\":\"{phase}\",\"endpoint\":{},\"peer\":{},\"peer_uid\":{},\"selected\":{},\"codec\":{},\"battery\":{battery},\"mic\":{mic},\"audio_available\":{audio_available},\"error\":{},\"passcode_required\":{}}}",
        json_string(&snapshot.endpoint),
        json_optional_string(snapshot.peer_name.as_deref()),
        json_optional_string(snapshot.peer_uid.as_deref()),
        json_optional_string(selected.as_deref()),
        json_optional_string(codec),
        json_optional_string(error),
        snapshot.passcode_required
    )
}

/// Run one direct-TCP host session driving a UI bridge handle.
pub fn run_session_ui(config: &HostConfig, runtime: UiRuntime) -> Result<RunSummary, HostError> {
    let factory = match config.decoder {
        DecoderKind::Native => native_factory_with_mode(config.video_decoder),
        DecoderKind::Null => null_factory(),
    };
    run_session_ui_with_factory(config, factory, runtime)
}

/// Run one direct-TCP host session with a caller-supplied decoder factory and
/// UI bridge handle (used by the GUI and its loopback tests).
pub fn run_session_ui_with_factory(
    config: &HostConfig,
    factory: Arc<dyn DecoderFactory>,
    runtime: UiRuntime,
) -> Result<RunSummary, HostError> {
    let mut ui_runtime = Some(runtime);
    let result = run_session_inner(config, factory, &mut ui_runtime);
    if let Err(err) = &result {
        if let Some(runtime) = ui_runtime.as_ref() {
            let state = Some(Arc::clone(&runtime.state));
            let passcode_required = matches!(err, HostError::PasscodeRequired { .. });
            ui::update_state(state.as_ref(), |snapshot| {
                snapshot.phase = UiPhase::Error;
                snapshot.last_error = Some(err.to_string());
                snapshot.passcode_required = passcode_required;
                snapshot.phone_battery = None;
                snapshot.phone_mic_echo = None;
                snapshot.format_audio_available = None;
                snapshot.audio_open_error = None;
                snapshot.audio_status = None;
            });
        }
    }
    result
}

/// Run one direct-TCP host session with caller-supplied decoder factories.
pub fn run_session_with_factory(
    config: &HostConfig,
    factory: Arc<dyn DecoderFactory>,
) -> Result<RunSummary, HostError> {
    let mut ui_runtime = None;
    run_session_inner(config, factory, &mut ui_runtime)
}

fn run_session_inner(
    config: &HostConfig,
    factory: Arc<dyn DecoderFactory>,
    ui_runtime: &mut Option<UiRuntime>,
) -> Result<RunSummary, HostError> {
    if crate::interrupt::interrupt_requested() {
        return Err(HostError::Interrupted);
    }
    let mut codec = Codec::from_raw(config.codec_raw)
        .ok_or_else(|| HostError::Args(format!("unsupported codec {}", config.codec_raw)))?;
    let ui_state = ui::state_handle(ui_runtime.as_ref());
    let ui_preview = ui::preview_handle(ui_runtime.as_ref());
    ui::update_state(ui_state.as_ref(), |snapshot| {
        snapshot.phase = UiPhase::Connecting;
        snapshot.endpoint.clone_from(&config.connect);
        snapshot.last_error = None;
        snapshot.passcode_required = false;
        snapshot.summary = None;
        snapshot.formats.clear();
        snapshot.selected = None;
        snapshot.cameras.clear();
        snapshot.camera_index = 0;
        snapshot.peer_name = None;
        snapshot.peer_uid = None;
        snapshot.last_button = None;
        snapshot.phone_battery = None;
        snapshot.phone_mic_echo = None;
        snapshot.format_audio_available = None;
        snapshot.audio_open_error = None;
        snapshot.audio_status = None;
    });
    let latency_profiler: Option<Arc<LatencyProfiler>> = config
        .profile_latency
        .then(|| Arc::new(LatencyProfiler::new(Instant::now())));
    let stream = resolve_and_connect(
        &config.connect,
        Duration::from_millis(config.connect_timeout_ms),
    )?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(Duration::from_millis(config.read_timeout_ms)))?;
    stream.set_write_timeout(Some(Duration::from_millis(config.write_timeout_ms)))?;
    let mut dump_paths = match config.dump_dir.as_deref() {
        Some(dir) => Some(DumpPaths::new(dir, codec)?),
        None => None,
    };
    let mut read_stream = stream.try_clone()?;
    let (tx, tx_join) = spawn_writer(stream);

    let stats = Arc::new(Stats::default());
    let stop = Arc::new(AtomicBool::new(false));

    let mut session = Session::new();
    session.handle(SessionEvent::TcpConnected);

    let mut frame_buffer = FrameBuffer::new();
    let mut read_buf = vec![0u8; READ_CHUNK];
    let mut workers: Option<MediaWorkers> = None;
    let mut control_join: Option<JoinHandle<()>> = None;
    let user_stop = Arc::new(AtomicBool::new(false));
    let mut selected: Option<SelectedFormat> = None;
    let mut handshake_sent = false;
    let mut dump_files_created = false;
    let mut auth_blocked = false;
    let mut pending_challenge: Option<u64> = None;
    let mut peer_name: Option<String> = None;
    let mut peer_uid: Option<String> = None;
    let mut rx_ack = AckTracker::new();
    let mut battery_tracker = BatteryChangeTracker::new();
    let mut battery_rejected_logged = false;
    let mut battery_last: Option<u8> = None;
    let mut last_audio_status_sync: Option<Instant> = None;
    let mut fatal: Option<HostError> = None;
    let mut first_rx_recorded = false;
    let mut next_frame_id: u64 = 0;
    #[allow(unused_assignments)]
    let mut stop_reason = StopReason::Error;

    let session_start = Instant::now();
    let deadline = config
        .seconds
        .map(|secs| session_start + Duration::from_secs(secs));
    let idle_limit =
        (config.idle_timeout_ms > 0).then(|| Duration::from_millis(config.idle_timeout_ms));
    let mut last_complete_frame = Instant::now();

    println!(
        "[host] connected {} ({})",
        config.connect,
        if config.ack_mode == AckMode::DecodeStart {
            "ack=decode-start"
        } else {
            "ack=receive"
        }
    );

    'read: loop {
        if crate::interrupt::interrupt_requested() {
            fatal = Some(HostError::Interrupted);
            stop_reason = StopReason::Interrupted;
            break;
        }
        // Before the handshake the dedicated control thread has not started
        // yet; poll the UI command channel for Stop so Disconnect works while
        // waiting for the peer's format list.
        if !handshake_sent {
            if let Some(runtime) = ui_runtime.as_mut() {
                if let Some(command_rx) = runtime.command_rx.as_ref() {
                    while let Ok(command) = command_rx.try_recv() {
                        if matches!(command, ui::ControlCommand::Stop) {
                            user_stop.store(true, Ordering::Relaxed);
                        }
                    }
                }
            }
        }
        if user_stop.load(Ordering::Relaxed) {
            stop_reason = StopReason::UserStop;
            break;
        }
        if let Some(err) = tx.error() {
            fatal = Some(HostError::Protocol(format!("TX thread failed: {err}")));
            stop_reason = StopReason::Error;
            break;
        }
        if let Some(deadline) = deadline {
            if Instant::now() >= deadline {
                stop_reason = StopReason::SecondsElapsed;
                break;
            }
        }
        if let Some(idle_limit) = idle_limit {
            if last_complete_frame.elapsed() >= idle_limit {
                println!(
                    "[host] idle timeout: no complete frame for {} ms; closing session",
                    idle_limit.as_millis()
                );
                stop_reason = StopReason::PeerClosed;
                break;
            }
        }
        if ui_state.is_some()
            && workers.is_some()
            && last_audio_status_sync.is_none_or(|at| at.elapsed() >= Duration::from_millis(100))
        {
            last_audio_status_sync = Some(Instant::now());
            let audio_status =
                workers
                    .as_ref()
                    .and_then(|w| w.audio_output.as_ref())
                    .map(|output| {
                        let monitor = output.monitor().snapshot();
                        let errors = output.error_monitor().snapshot();
                        UiAudioStatus {
                            device: output.device_name().to_owned(),
                            microphone_capable: output.is_microphone_capable(),
                            microphone_capture: output.microphone_capture().map(str::to_owned),
                            peak_level: (f32::from(monitor.peak_sample) / 32_768.0).clamp(0.0, 1.0),
                            stream_errors: errors.count,
                            last_stream_error: errors.last,
                        }
                    });
            let audio_open_error = workers
                .as_ref()
                .and_then(|w| w.audio_open_error.as_ref())
                .cloned();
            let stats_snapshot = stats.snapshot();
            ui::update_state(ui_state.as_ref(), |snapshot| {
                // Keep stats fresh even when video pauses while audio flows.
                snapshot.stats = stats_snapshot;
                if let Some(audio_status) = audio_status {
                    snapshot.audio_status = Some(audio_status);
                    snapshot.audio_open_error = None;
                } else if let Some(error) = audio_open_error {
                    snapshot.audio_open_error = Some(error);
                }
            });
        }

        match read_stream.read(read_buf.as_mut_slice()) {
            Ok(0) => {
                stop_reason = StopReason::PeerClosed;
                break;
            }
            Ok(n) => {
                if let Err(e) = frame_buffer.push(&read_buf[..n]) {
                    fatal = Some(HostError::Proto(e));
                    stop_reason = StopReason::Error;
                    break;
                }
                loop {
                    match frame_buffer.pop_frame() {
                        Ok(Some(frame)) => {
                            last_complete_frame = Instant::now();
                            Stats::inc(&stats.rx_frames);
                            Stats::add(&stats.rx_bytes, frame.total_len() as u64);
                            let msg = match Message::from_frame(&frame) {
                                Ok(m) => m,
                                Err(e) => {
                                    fatal = Some(HostError::Proto(e));
                                    stop_reason = StopReason::Error;
                                    break 'read;
                                }
                            };
                            let _ = session.handle_message(&msg);

                            match msg {
                                Message::DeviceBlock(dev) => {
                                    Stats::inc(&stats.control_rx);
                                    let name = dev.name.clone();
                                    let uid_hex = dev.uid_hex();
                                    println!(
                                        "[host] device \"{}\" uid={} category={} constant={}",
                                        name, uid_hex, dev.category, dev.constant
                                    );
                                    peer_name = Some(name.clone());
                                    peer_uid = Some(uid_hex.clone());
                                    ui::update_state(ui_state.as_ref(), |snapshot| {
                                        snapshot.peer_name = Some(name);
                                        snapshot.peer_uid = Some(uid_hex);
                                        snapshot.stats = stats.snapshot();
                                    });
                                }
                                Message::Challenge(ch) => {
                                    Stats::inc(&stats.control_rx);
                                    pending_challenge = Some(ch.challenge);
                                    if let Some(pass) = &config.passcode {
                                        let hash = passcode_hash(pass);
                                        if let Some(reply) = ch.reply_for_hash(hash) {
                                            match reply.to_frame() {
                                                Ok(frame_tx) => {
                                                    if tx.send(frame_tx) {
                                                        Stats::inc(&stats.challenge_replies);
                                                        auth_blocked = false;
                                                        println!(
                                                            "[host] passcode reply sent for 0x17 challenge"
                                                        );
                                                    } else {
                                                        fatal = Some(HostError::Protocol(
                                                            "TX queue closed/full sending 0x17 reply"
                                                                .to_owned(),
                                                        ));
                                                        stop_reason = StopReason::Error;
                                                        break 'read;
                                                    }
                                                }
                                                Err(e) => {
                                                    fatal = Some(HostError::Proto(e));
                                                    stop_reason = StopReason::Error;
                                                    break 'read;
                                                }
                                            }
                                        } else {
                                            auth_blocked = true;
                                            println!(
                                                "[host] 0x17 challenge received but --passcode is empty; cannot reply"
                                            );
                                        }
                                    } else {
                                        auth_blocked = true;
                                        println!(
                                            "[host] passcode required: 0x17 challenge 0x{:016x} (pass --passcode)",
                                            ch.challenge
                                        );
                                    }
                                }
                                Message::FormatList(list) => {
                                    Stats::inc(&stats.control_rx);
                                    if handshake_sent {
                                        // Duplicate/late format list after handshake; ignore.
                                        continue;
                                    }
                                    if auth_blocked {
                                        fatal = Some(HostError::PasscodeRequired {
                                            challenge: pending_challenge.unwrap_or(0),
                                        });
                                        stop_reason = StopReason::Error;
                                        break 'read;
                                    }
                                    let (entry, fps) = match select_format(&list, config) {
                                        Ok(v) => v,
                                        Err(e) => {
                                            fatal = Some(e);
                                            stop_reason = StopReason::Error;
                                            break 'read;
                                        }
                                    };
                                    let mut select = match FormatSelect::new(
                                        config.audio,
                                        codec,
                                        entry.width,
                                        entry.height,
                                        fps,
                                    ) {
                                        Ok(s) => s,
                                        Err(e) => {
                                            fatal = Some(HostError::Proto(e));
                                            stop_reason = StopReason::Error;
                                            break 'read;
                                        }
                                    };
                                    println!(
                                        "[host] formats: flags=0x{:08x} audio_available={} hevc_advertised={} count={} [{}]",
                                        list.flags,
                                        list.audio_available(),
                                        list.hevc_advertised(),
                                        list.formats.len(),
                                        format_list_string(&list)
                                    );
                                    ui::update_state(ui_state.as_ref(), |snapshot| {
                                        snapshot.formats.clone_from(&list.formats);
                                        snapshot.format_audio_available =
                                            Some(list.audio_available());
                                        snapshot.stats = stats.snapshot();
                                    });
                                    // Build decoders and open dumps before sending
                                    // the handshake so unsupported codecs or init
                                    // errors never start the phone encoder or leave
                                    // empty dump files behind.
                                    let decoders = match create_decoders(
                                        &factory,
                                        codec,
                                        entry.width,
                                        entry.height,
                                    ) {
                                        Ok(d) => d,
                                        Err(hevc_error) if codec == Codec::Hevc => {
                                            // HEVC decoder unavailable: negotiate
                                            // H.264 instead (reference macOS host
                                            // falls back to H.264 on HEVC decoder
                                            // creation failure).
                                            eprintln!(
                                                "[host] HEVC decoder unavailable ({hevc_error}); falling back to H.264"
                                            );
                                            codec = Codec::H264;
                                            select = match FormatSelect::new(
                                                config.audio,
                                                codec,
                                                entry.width,
                                                entry.height,
                                                fps,
                                            ) {
                                                Ok(s) => s,
                                                Err(e) => {
                                                    fatal = Some(HostError::Proto(e));
                                                    stop_reason = StopReason::Error;
                                                    break 'read;
                                                }
                                            };
                                            match create_decoders(
                                                &factory,
                                                codec,
                                                entry.width,
                                                entry.height,
                                            ) {
                                                Ok(d) => d,
                                                Err(e) => {
                                                    fatal = Some(e);
                                                    stop_reason = StopReason::Error;
                                                    break 'read;
                                                }
                                            }
                                        }
                                        Err(e) => {
                                            fatal = Some(e);
                                            stop_reason = StopReason::Error;
                                            break 'read;
                                        }
                                    };
                                    let hc_frame = match SESSION_HOST_CONSTANTS.to_frame() {
                                        Ok(f) => f,
                                        Err(e) => {
                                            fatal = Some(HostError::Proto(e));
                                            stop_reason = StopReason::Error;
                                            break 'read;
                                        }
                                    };
                                    let fs_frame = match select.to_frame() {
                                        Ok(f) => f,
                                        Err(e) => {
                                            fatal = Some(HostError::Proto(e));
                                            stop_reason = StopReason::Error;
                                            break 'read;
                                        }
                                    };
                                    let media_dumps = match open_dumps(dump_paths.as_ref()) {
                                        Ok(d) => d,
                                        Err(e) => {
                                            fatal = Some(e);
                                            stop_reason = StopReason::Error;
                                            break 'read;
                                        }
                                    };
                                    dump_files_created = media_dumps.is_some();
                                    if let Some(profiler) = latency_profiler.as_ref() {
                                        profiler.record_handshake(Instant::now());
                                    }
                                    if !tx.send(hc_frame) || !tx.send(fs_frame) {
                                        fatal = Some(HostError::Protocol(
                                            "TX queue closed/full sending handshake".to_owned(),
                                        ));
                                        stop_reason = StopReason::Error;
                                        break 'read;
                                    }
                                    selected = Some(SelectedFormat { selection: select });
                                    handshake_sent = true;
                                    ui::update_state(ui_state.as_ref(), |snapshot| {
                                        snapshot.selected.clone_from(&selected);
                                        snapshot.phase = UiPhase::Connected;
                                        snapshot.stats = stats.snapshot();
                                    });
                                    println!(
                                        "[host] handshake sent: 0x11 ({},{}) then 0x0b {}",
                                        SESSION_HOST_CONSTANTS.first,
                                        SESSION_HOST_CONSTANTS.second,
                                        SelectedFormat { selection: select }
                                    );
                                    match start_media(
                                        config,
                                        codec,
                                        entry.width,
                                        entry.height,
                                        config.audio && list.audio_available(),
                                        decoders,
                                        media_dumps,
                                        ui_preview.clone(),
                                        peer_name.as_deref().unwrap_or("Android device"),
                                        peer_uid.as_deref().unwrap_or("device"),
                                        &tx,
                                        Arc::clone(&stats),
                                        Arc::clone(&stop),
                                        latency_profiler.as_ref().map(Arc::clone),
                                    ) {
                                        Ok(w) => {
                                            if let Some(runtime) = ui_runtime.as_mut() {
                                                if let Some(command_rx) = runtime.command_rx.take()
                                                {
                                                    let ctrl_tx = tx.clone();
                                                    let ctrl_queue = Arc::clone(&w.queue);
                                                    let ctrl_state =
                                                        Some(Arc::clone(&runtime.state));
                                                    let ctrl_stop = Arc::clone(&stop);
                                                    let ctrl_user_stop = Arc::clone(&user_stop);
                                                    let ctrl_audio = config.audio;
                                                    match thread::Builder::new()
                                                        .name("phone-webcam-control".to_owned())
                                                        .spawn(move || {
                                                            control_loop(
                                                                command_rx,
                                                                ctrl_tx,
                                                                ctrl_queue,
                                                                ctrl_state,
                                                                ctrl_stop,
                                                                ctrl_user_stop,
                                                                codec,
                                                                ctrl_audio,
                                                            );
                                                        }) {
                                                        Ok(join) => control_join = Some(join),
                                                        Err(e) => {
                                                            eprintln!(
                                                                "[host] warning: failed to spawn control thread: {e}"
                                                            );
                                                        }
                                                    }
                                                }
                                            }
                                            workers = Some(w);
                                        }
                                        Err(e) => {
                                            fatal = Some(e);
                                            stop_reason = StopReason::Error;
                                            break 'read;
                                        }
                                    }
                                }
                                Message::Video(vf) => {
                                    let rx_at = if let Some(profiler) = latency_profiler.as_ref() {
                                        let rx_at = Instant::now();
                                        if !first_rx_recorded {
                                            profiler.record_first_rx(rx_at);
                                            first_rx_recorded = true;
                                        }
                                        Some(rx_at)
                                    } else {
                                        None
                                    };
                                    Stats::inc(&stats.video_rx);
                                    let info = classify_access_unit(codec, &vf.data);
                                    if info.kind == AccessUnitKind::ConfigOnly {
                                        Stats::inc(&stats.video_config_rx);
                                    }
                                    let received_at = Instant::now();
                                    if workers.is_some() && config.ack_mode == AckMode::Receive {
                                        let ack =
                                            rx_ack.make_receive_ack(vf.pts_seconds, received_at);
                                        match ack.to_frame() {
                                            Ok(frame_tx) => {
                                                if tx.send(frame_tx) {
                                                    Stats::inc(&stats.acks_sent);
                                                } else {
                                                    fatal = Some(HostError::Protocol(
                                                        "TX queue closed/full sending 0x09"
                                                            .to_owned(),
                                                    ));
                                                    stop_reason = StopReason::Error;
                                                    break 'read;
                                                }
                                            }
                                            Err(e) => {
                                                fatal = Some(HostError::Proto(e));
                                                stop_reason = StopReason::Error;
                                                break 'read;
                                            }
                                        }
                                    }
                                    if let Some(w) = workers.as_ref() {
                                        let trace = rx_at.and_then(|rx_at| {
                                            if !matches!(
                                                info.kind,
                                                AccessUnitKind::Idr | AccessUnitKind::NonIdr
                                            ) {
                                                return None;
                                            }
                                            let frame_id = next_frame_id;
                                            next_frame_id = next_frame_id.saturating_add(1);
                                            let enqueued_at = Instant::now();
                                            Some(FrameTrace::new(frame_id, rx_at, enqueued_at))
                                        });
                                        let chunk = VideoChunk {
                                            pts_seconds: vf.pts_seconds,
                                            data: vf.data,
                                            info,
                                            received_at,
                                            trace,
                                        };
                                        let _ = w.queue.push(chunk);
                                        ui::update_state(ui_state.as_ref(), |snapshot| {
                                            if snapshot.phase == UiPhase::Connected {
                                                snapshot.phase = UiPhase::Streaming;
                                            }
                                            snapshot.stats = stats.snapshot();
                                        });
                                    }
                                }
                                Message::Audio(af) => {
                                    Stats::inc(&stats.audio_rx);
                                    if let Some(w) = workers.as_ref() {
                                        if let Some(audio_tx) = w.audio_tx.as_ref() {
                                            match audio_tx.try_send(af.opus) {
                                                Ok(()) | Err(TrySendError::Disconnected(_)) => {}
                                                Err(TrySendError::Full(_)) => {
                                                    Stats::inc(&stats.audio_dropped);
                                                }
                                            }
                                        }
                                    }
                                }
                                Message::Button(button) => {
                                    Stats::inc(&stats.control_rx);
                                    let mut parsed_battery = None;
                                    let parsed_mic =
                                        if button.button == phone_as_webcam_proto::BUTTON_MIC {
                                            Some(button.raw_value() != 0)
                                        } else {
                                            None
                                        };
                                    if button.button == BUTTON_BATTERY {
                                        let raw = button.raw_value();
                                        match PhoneBattery::from_raw(raw, Instant::now()) {
                                            Some(battery) => {
                                                battery_last = Some(battery.percent());
                                                if let Some(notice) =
                                                    battery_tracker.observe(battery.percent())
                                                {
                                                    println!("[host] {notice}");
                                                }
                                                parsed_battery = Some(battery);
                                            }
                                            None => {
                                                if !battery_rejected_logged {
                                                    battery_rejected_logged = true;
                                                    eprintln!(
                                                        "[host] warning: ignoring invalid battery value raw={raw} (expected 0..=100); further invalid values are ignored silently"
                                                    );
                                                }
                                            }
                                        }
                                    } else {
                                        println!(
                                            "[host] button button={} value_bits=0x{:08x} raw={}",
                                            button.button,
                                            button.value_bits,
                                            button.raw_value()
                                        );
                                    }
                                    let rejected_battery =
                                        button.button == BUTTON_BATTERY && parsed_battery.is_none();
                                    ui::update_state(ui_state.as_ref(), |snapshot| {
                                        if !rejected_battery {
                                            snapshot.last_button =
                                                Some((button.button, button.value_bits));
                                        }
                                        if let Some(battery) = parsed_battery {
                                            snapshot.phone_battery = Some(battery);
                                        }
                                        if let Some(mic_on) = parsed_mic {
                                            snapshot.phone_mic_echo = Some(mic_on);
                                        }
                                        snapshot.stats = stats.snapshot();
                                    });
                                }
                                Message::CameraList(list) => {
                                    Stats::inc(&stats.control_rx);
                                    println!(
                                        "[host] cameras count={} current={} names=[{}]",
                                        list.cameras.len(),
                                        list.current_index,
                                        list.cameras.join(", ")
                                    );
                                    ui::update_state(ui_state.as_ref(), |snapshot| {
                                        snapshot.cameras.clone_from(&list.cameras);
                                        snapshot.camera_index = list.current_index;
                                        snapshot.stats = stats.snapshot();
                                    });
                                }
                                Message::FocusDistance(fd) => {
                                    Stats::inc(&stats.control_rx);
                                    println!(
                                        "[host] focus distance flags=0x{:08x} distance={}",
                                        fd.flags, fd.distance
                                    );
                                }
                                Message::IsoInfo(_)
                                | Message::ExpTimeInfo(_)
                                | Message::ExpBiasInfo(_)
                                | Message::WbInfo(_)
                                | Message::Authorized
                                | Message::Legacy06 => {
                                    Stats::inc(&stats.control_rx);
                                }
                                Message::Reset => {
                                    Stats::inc(&stats.control_rx);
                                    stop_reason = StopReason::Reset;
                                    break 'read;
                                }
                                Message::HandshakeRequest => {
                                    Stats::inc(&stats.control_rx);
                                    match Message::HandshakeReply.to_frame() {
                                        Ok(frame_tx) => {
                                            if !tx.send(frame_tx) {
                                                fatal = Some(HostError::Protocol(
                                                    "TX queue closed/full sending 0x04 reply"
                                                        .to_owned(),
                                                ));
                                                stop_reason = StopReason::Error;
                                                break 'read;
                                            }
                                        }
                                        Err(e) => {
                                            fatal = Some(HostError::Proto(e));
                                            stop_reason = StopReason::Error;
                                            break 'read;
                                        }
                                    }
                                }
                                Message::Unknown(frame) => {
                                    Stats::inc(&stats.unknown_rx);
                                    println!(
                                        "[host] unknown frame type=0x{:02x} len={}",
                                        frame.msg_type,
                                        frame.total_len()
                                    );
                                }
                                _ => {
                                    // Outbound-only/validated messages from the phone are
                                    // counted as control frames and ignored.
                                    Stats::inc(&stats.control_rx);
                                }
                            }
                        }
                        Ok(None) => break,
                        Err(e) => {
                            fatal = Some(HostError::Proto(e));
                            stop_reason = StopReason::Error;
                            break 'read;
                        }
                    }
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::ConnectionReset
                        | ErrorKind::ConnectionAborted
                        | ErrorKind::BrokenPipe
                ) =>
            {
                stop_reason = StopReason::PeerClosed;
                break;
            }
            Err(e) => {
                fatal = Some(HostError::Io(e));
                stop_reason = StopReason::Error;
                break;
            }
        }
    }

    // Snapshot queue stats before closing discards pending items.
    let queue_stats = workers.as_ref().map(|w| w.queue.stats());
    let video_sink_name = workers.as_ref().and_then(|w| w.video_sink_name.clone());
    let mut audio_summary = None;
    let mut worker_errors = Vec::new();

    stop.store(true, Ordering::Relaxed);
    if let Some(join) = control_join.take() {
        let _ = join.join();
    }
    if let Some(mut w) = workers.take() {
        w.queue.close();
        drop(w.audio_tx.take());
        // Stop the audio worker and close the device stream promptly so the
        // output callback cannot accumulate spurious teardown underruns while
        // video/sink threads finish. Snapshot counters after dropping the
        // stream (cpal joins its callback thread on drop), keeping metadata
        // and the monitor handle first.
        if let Some(join) = w.audio_join.take() {
            match join.join() {
                Ok(Ok(())) => {}
                Ok(Err(e)) => worker_errors.push(format!("audio worker: {e}")),
                Err(_) => worker_errors.push("audio worker panicked".to_owned()),
            }
        }
        #[cfg(windows)]
        if let Some(sar) = w.sar_endpoint.take() {
            let sar_status = sar.status();
            println!(
                "[audio-sar] stopped: periods={} underruns={} events={} error={:?}",
                sar_status.periods_fed,
                sar_status.underrun_periods,
                sar_status.notification_events,
                sar_status.last_error
            );
            if let Err(e) = sar.shutdown() {
                worker_errors.push(format!("audio-sar: {e}"));
            }
        }
        if let Some(output) = w.audio_output.take() {
            // pause() is best-effort/asynchronous (on WASAPI it enqueues a
            // command); drop(output) joins the backend thread and is the
            // barrier that guarantees no further callbacks before snapshots.
            let _ = output.pause();
            let monitor = output.monitor();
            let error_monitor = output.error_monitor();
            let device = output.device_name().to_owned();
            let sample_format = output.sample_format().to_owned();
            let sample_rate = output.sample_rate();
            let channels = output.channels();
            drop(output);
            let snapshot = monitor.snapshot();
            let errors = error_monitor.snapshot();
            audio_summary = Some(AudioOutputSummary {
                device,
                sample_format,
                sample_rate,
                channels,
                total_frames: snapshot.total_frames,
                audio_frames: snapshot.audio_frames,
                prefill_frames: snapshot.prefill_frames,
                underrun_frames: snapshot.underrun_frames,
                trimmed_samples: snapshot.trimmed_samples,
                hard_trim_events: snapshot.hard_trim_events,
                queue_pushed: snapshot.queue_pushed,
                queue_dropped: snapshot.queue_dropped,
                stream_errors: errors.count,
                stream_error: errors.last,
            });
        }
        if let Some(join) = w.video_join.take() {
            match join.join() {
                Ok(Ok(())) => {}
                Ok(Err(e)) => worker_errors.push(format!("video worker: {e}")),
                Err(_) => worker_errors.push("video worker panicked".to_owned()),
            }
        }
        if let Some(sink) = w.video_sink.take() {
            if let Err(e) = sink.finish() {
                worker_errors.push(format!("video sink: {e}"));
            }
        }
    }
    tx.close();
    if tx_join.join().is_err() {
        worker_errors.push("TX thread panicked".to_owned());
    }
    let tx_stats = tx.stats();
    if fatal.is_none()
        && tx_stats.error.is_some()
        && stop_reason != StopReason::PeerClosed
        && stop_reason != StopReason::Reset
    {
        fatal = Some(HostError::Protocol(format!(
            "TX thread failed: {}",
            tx_stats.error.as_deref().unwrap_or("unknown")
        )));
        stop_reason = StopReason::Error;
    }
    if fatal.is_none() && !worker_errors.is_empty() {
        fatal = Some(HostError::Protocol(worker_errors.join("; ")));
        stop_reason = StopReason::Error;
    }

    let summary = RunSummary {
        stop_reason,
        selected,
        stats: stats.snapshot(),
        tx: tx_stats,
        queue: queue_stats,
        dump_dir: dump_paths.as_ref().map(|d| d.dir.clone()),
        dump_video: dump_paths
            .as_ref()
            .filter(|_| dump_files_created)
            .map(|d| d.video.clone()),
        dump_audio: dump_paths
            .as_ref()
            .filter(|_| dump_files_created)
            .map(|d| d.audio.clone()),
        dump_summary: dump_paths.as_ref().map(|d| d.summary.clone()),
        video_sink_name,
        audio_output: audio_summary,
        latency: latency_profiler.as_deref().map(LatencyProfiler::finish),
        worker_errors,
        peer_name,
        phone_battery_last: battery_last,
    };

    ui::update_state(ui_state.as_ref(), |snapshot| {
        snapshot.phase = if summary.stop_reason == StopReason::Error {
            UiPhase::Error
        } else {
            UiPhase::Ended
        };
        snapshot.stats = summary.stats;
        snapshot.summary = Some(summary.clone());
        snapshot.phone_battery = None;
        snapshot.phone_mic_echo = None;
        snapshot.format_audio_available = None;
        snapshot.audio_open_error = None;
        snapshot.audio_status = None;
    });

    if let Some(d) = dump_paths.as_mut() {
        if let Err(e) = write_summary_file(&summary, &d.summary) {
            eprintln!(
                "[host] warning: failed to write {}: {e}",
                d.summary.display()
            );
        }
    }
    print_summary(&summary);

    if summary.stop_reason != StopReason::Error
        && summary.stop_reason != StopReason::Interrupted
        && pending_challenge.is_some()
        && handshake_sent
        && summary.stats.video_rx == 0
    {
        eprintln!(
            "[host] warning: no video received after answering 0x17; passcode may have been rejected (Access denied) or the phone did not start streaming"
        );
    }

    if let Some(err) = fatal {
        return Err(err);
    }
    Ok(summary)
}

fn write_summary_file(summary: &RunSummary, path: &Path) -> Result<(), std::io::Error> {
    let mut f = File::create(path)?;
    f.write_all(format_summary(summary).as_bytes())?;
    f.flush()
}

fn format_summary(s: &RunSummary) -> String {
    let mut out = String::new();
    out.push_str("--- session summary ---\n");
    out.push_str(&format!("stop_reason={}\n", s.stop_reason));
    if let Some(sel) = &s.selected {
        out.push_str(&format!("selected_format={sel}\n"));
    }
    if let Some(name) = &s.peer_name {
        out.push_str(&format!("peer_name=\"{name}\"\n"));
    }
    if let Some(percent) = s.phone_battery_last {
        out.push_str(&format!("phone_battery_last={percent}%\n"));
    }
    out.push_str(&format!(
        "rx_frames={} rx_bytes={}\n",
        s.stats.rx_frames, s.stats.rx_bytes
    ));
    out.push_str(&format!(
        "rx: video={} (config={}) audio={} control={} unknown={}\n",
        s.stats.video_rx,
        s.stats.video_config_rx,
        s.stats.audio_rx,
        s.stats.control_rx,
        s.stats.unknown_rx
    ));
    out.push_str(&format!(
        "tx: frames={} bytes={} acks={} challenge_replies={}\n",
        s.tx.sent_frames, s.tx.sent_bytes, s.stats.acks_sent, s.stats.challenge_replies
    ));
    if let Some(error) = &s.tx.error {
        out.push_str(&format!("tx_error={error}\n"));
    }
    out.push_str(&format!(
        "video: processed={} decoded={} skipped={} dropped_acks={} epochs={} decode_errors={}\n",
        s.stats.video_processed,
        s.stats.video_decoded,
        s.stats.video_skipped,
        s.stats.video_dropped_acks,
        s.stats.video_epoch_resets,
        s.stats.video_decode_errors
    ));
    if let Some(q) = &s.queue {
        out.push_str(&format!(
            "queue: max_bytes={} dropped_frames={} overflow_events={}\n",
            q.max_queued_bytes, q.dropped_frames, q.overflow_events
        ));
    }
    if let Some(name) = &s.video_sink_name {
        out.push_str(&format!(
            "video_sink: shm name={} published={} dropped={} publish_errors={} resizes={}\n",
            name,
            s.stats.video_published,
            s.stats.video_dropped_sink,
            s.stats.video_publish_errors,
            s.stats.video_sink_resizes
        ));
    }
    out.push_str(&format!(
        "audio: processed={} decoded={} samples={} bytes={} dropped={} decode_errors={}\n",
        s.stats.audio_processed,
        s.stats.audio_decoded,
        s.stats.audio_samples,
        s.stats.audio_bytes,
        s.stats.audio_dropped,
        s.stats.audio_decode_errors
    ));
    if let Some(a) = &s.audio_output {
        out.push_str(&format!(
            "audio_output: device=\"{}\" format={} rate={} channels={} frames={} audio_frames={} prefill_frames={} underruns={} trimmed_samples={} trims={} queue_pushed={} queue_dropped={} stream_errors={}",
            a.device,
            a.sample_format,
            a.sample_rate,
            a.channels,
            a.total_frames,
            a.audio_frames,
            a.prefill_frames,
            a.underrun_frames,
            a.trimmed_samples,
            a.hard_trim_events,
            a.queue_pushed,
            a.queue_dropped,
            a.stream_errors
        ));
        if let Some(error) = &a.stream_error {
            out.push_str(&format!(" stream_error={error:?}"));
        }
        out.push('\n');
    }
    out.push_str(&crate::latency::format_summary_lines(s.latency.as_ref()));
    if !s.worker_errors.is_empty() {
        out.push_str(&format!("worker_errors={}\n", s.worker_errors.join("; ")));
    }
    if let Some(v) = &s.dump_video {
        out.push_str(&format!("dump_video={}\n", v.display()));
    }
    if let Some(a) = &s.dump_audio {
        out.push_str(&format!("dump_audio={}\n", a.display()));
    }
    if let Some(sum) = &s.dump_summary {
        out.push_str(&format!("dump_summary={}\n", sum.display()));
    }
    out
}

fn print_summary(s: &RunSummary) {
    print!("{}", format_summary(s));
    if let Some(d) = &s.dump_dir {
        println!("dump_dir={}", d.display());
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{
            ErrorKind,
            Read,
            Write,
        },
        net::TcpListener,
        sync::Mutex,
    };

    use phone_as_webcam_proto::{
        AudioFrame,
        DeviceBlock,
        TimingAck,
        VideoFrame,
        FLAG_AUDIO_AVAILABLE,
    };
    #[cfg(windows)]
    use phone_as_webcam_sinks::CrossSessionShmReader;
    use phone_as_webcam_sinks::{
        ShmFramePublisher,
        ShmFrameReader,
    };

    use super::*;

    fn base_cfg() -> HostConfig {
        HostConfig {
            connect: "127.0.0.1:1".to_owned(),
            decoder: DecoderKind::Null,
            audio_output: AudioOutputMode::None,
            video_sink: VideoSinkMode::None,
            ..HostConfig::default()
        }
    }

    #[test]
    fn select_prefers_720p30_then_480p30_then_first() {
        let list = FormatList::new(
            1,
            vec![
                FormatEntry::new(640, 480, 30.0),
                FormatEntry::new(1920, 1080, 30.0),
                FormatEntry::new(1280, 720, 30.0),
            ],
        );
        let (e, fps) = select_format(&list, &base_cfg()).unwrap();
        assert_eq!((e.width, e.height), (1280, 720));
        assert!((fps - 30.0).abs() < 1e-6);

        let list2 = FormatList::new(
            1,
            vec![
                FormatEntry::new(640, 480, 30.0),
                FormatEntry::new(1920, 1080, 30.0),
            ],
        );
        let (e2, _) = select_format(&list2, &base_cfg()).unwrap();
        assert_eq!((e2.width, e2.height), (640, 480));

        let list3 = FormatList::new(1, vec![FormatEntry::new(960, 540, 25.0)]);
        let (e3, fps3) = select_format(&list3, &base_cfg()).unwrap();
        assert_eq!((e3.width, e3.height), (960, 540));
        assert!((fps3 - 25.0).abs() < 1e-6);
    }

    #[test]
    fn select_explicit_override_and_errors() {
        let list = FormatList::new(
            1,
            vec![
                FormatEntry::new(1920, 1080, 30.0),
                FormatEntry::new(1920, 1080, 60.0),
            ],
        );
        let mut cfg = base_cfg();
        cfg.width = Some(1920);
        cfg.height = Some(1080);
        let (e, fps) = select_format(&list, &cfg).unwrap();
        assert_eq!((e.width, e.height), (1920, 1080));
        assert!((fps - 30.0).abs() < 1e-6);
        cfg.fps = Some(60.0);
        let (e, fps) = select_format(&list, &cfg).unwrap();
        assert!((e.fps - 60.0).abs() < 1e-6);
        assert!((fps - 60.0).abs() < 1e-6);
        cfg.width = Some(1280);
        assert!(select_format(&list, &cfg).is_err());
        assert!(select_format(&FormatList::new(1, vec![]), &base_cfg()).is_err());
    }

    #[test]
    fn loopback_handshake_config_coalescing_and_single_ack() {
        use std::{
            io::{
                ErrorKind,
                Read,
                Write,
            },
            net::TcpListener,
        };

        use phone_as_webcam_proto::{
            DeviceBlock,
            FormatSelect,
            FrameBuffer,
            HostConstants,
            TimingAck,
            VideoFrame,
            FLAG_AUDIO_AVAILABLE,
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            let dev = DeviceBlock::android([0x11; 16], "TestPhone")
                .to_frame()
                .unwrap()
                .encode()
                .unwrap();
            let formats = FormatList::new(
                FLAG_AUDIO_AVAILABLE,
                vec![FormatEntry::new(1280, 720, 30.0)],
            )
            .to_frame()
            .unwrap()
            .encode()
            .unwrap();
            s.write_all(&dev).unwrap();
            s.write_all(&formats).unwrap();

            let mut buf = FrameBuffer::new();
            let mut rbuf = [0u8; 4096];
            let mut saw_hc = false;
            let mut saw_fs = false;
            let deadline = Instant::now() + Duration::from_secs(2);
            while (!saw_hc || !saw_fs) && Instant::now() < deadline {
                match s.read(&mut rbuf) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.push(&rbuf[..n]).unwrap();
                        while let Some(f) = buf.pop_frame().unwrap() {
                            if f.msg_type == 0x11 {
                                saw_hc = HostConstants::from_frame(&f).unwrap()
                                    == HostConstants::DEFAULT;
                            }
                            if f.msg_type == 0x0b {
                                let fs = FormatSelect::from_frame(&f).unwrap();
                                assert_eq!((fs.width, fs.height), (1280, 720));
                                assert!(fs.audio_enable);
                                saw_fs = true;
                            }
                        }
                    }
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                    Err(_) => break,
                }
            }
            assert!(saw_hc && saw_fs);

            let cfg_unit = vec![
                0, 0, 0, 1, 0x67, 0x64, 0x00, 0x0a, 0, 0, 0, 1, 0x68, 0xee, 0x06,
            ];
            let idr_unit = vec![0, 0, 0, 1, 0x65, 0xb8, 0x40];
            let f0 = VideoFrame::new(1.25, cfg_unit)
                .unwrap()
                .to_frame()
                .unwrap()
                .encode()
                .unwrap();
            let f1 = VideoFrame::new(1.25, idr_unit)
                .unwrap()
                .to_frame()
                .unwrap()
                .encode()
                .unwrap();
            s.write_all(&f0).unwrap();
            s.write_all(&f1).unwrap();

            let mut acks = Vec::new();
            let deadline = Instant::now() + Duration::from_secs(2);
            while acks.is_empty() && Instant::now() < deadline {
                match s.read(&mut rbuf) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.push(&rbuf[..n]).unwrap();
                        while let Some(f) = buf.pop_frame().unwrap() {
                            if f.msg_type == 0x09 {
                                acks.push(TimingAck::from_frame(&f).unwrap());
                            }
                        }
                    }
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                    Err(_) => break,
                }
            }
            assert_eq!(acks.len(), 1);
            assert_eq!(acks[0].echo_ts, 1.25);
            // Drop the connection; host observes PeerClosed and exits.
        });

        let mut cfg = base_cfg();
        cfg.connect = addr.to_string();
        cfg.seconds = Some(5);
        cfg.read_timeout_ms = 50;
        let summary = run_session(&cfg).unwrap();
        server.join().unwrap();

        assert_eq!(summary.stop_reason, StopReason::PeerClosed);
        assert_eq!(summary.stats.rx_frames, 4);
        assert_eq!(summary.stats.video_rx, 2);
        assert_eq!(summary.stats.video_config_rx, 1);
        assert_eq!(summary.stats.video_decoded, 1);
        assert_eq!(summary.stats.acks_sent, 1);
        assert_eq!(summary.tx.sent_frames, 3);
        assert_eq!(summary.worker_errors.len(), 0);
    }

    #[test]
    fn loopback_passcode_required_withholds_handshake() {
        use std::{
            io::{
                ErrorKind,
                Read,
                Write,
            },
            net::TcpListener,
        };

        use phone_as_webcam_proto::{
            Challenge,
            DeviceBlock,
            FormatSelect,
            FrameBuffer,
            HostConstants,
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            // Android sends optional 0x17 first, then 0x01/0x0a/0x18.
            let challenge = Challenge::new(0x1234_5678_9abc_def0)
                .to_frame()
                .unwrap()
                .encode()
                .unwrap();
            let dev = DeviceBlock::android([0x22; 16], "LockedPhone")
                .to_frame()
                .unwrap()
                .encode()
                .unwrap();
            let formats = FormatList::new(1, vec![FormatEntry::new(1280, 720, 30.0)])
                .to_frame()
                .unwrap()
                .encode()
                .unwrap();
            s.write_all(&challenge).unwrap();
            s.write_all(&dev).unwrap();
            s.write_all(&formats).unwrap();

            // Host must not send 0x11 or 0x0b without a passcode answer.
            let mut buf = FrameBuffer::new();
            let mut rbuf = [0u8; 4096];
            let deadline = Instant::now() + Duration::from_millis(800);
            while Instant::now() < deadline {
                match s.read(&mut rbuf) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.push(&rbuf[..n]).unwrap();
                        while let Some(f) = buf.pop_frame().unwrap() {
                            assert_ne!(
                                f.msg_type,
                                HostConstants::MESSAGE_TYPE,
                                "host sent 0x11 despite missing passcode"
                            );
                            assert_ne!(
                                f.msg_type,
                                FormatSelect::MESSAGE_TYPE,
                                "host sent 0x0b despite missing passcode"
                            );
                        }
                    }
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                    Err(_) => break,
                }
            }
        });

        let mut cfg = base_cfg();
        cfg.connect = addr.to_string();
        cfg.seconds = Some(5);
        cfg.read_timeout_ms = 50;
        let err = run_session(&cfg).unwrap_err();
        server.join().unwrap();
        match err {
            HostError::PasscodeRequired { challenge } => {
                assert_eq!(challenge, 0x1234_5678_9abc_def0);
            }
            other => panic!("expected PasscodeRequired, got {other}"),
        }
    }

    fn encode_device() -> Vec<u8> {
        DeviceBlock::android([0x44; 16], "TestPhone")
            .to_frame()
            .unwrap()
            .encode()
            .unwrap()
    }

    fn encode_formats(flags: u32, formats: &[(u32, u32, f32)]) -> Vec<u8> {
        let entries = formats
            .iter()
            .map(|&(w, h, fps)| FormatEntry::new(w, h, fps))
            .collect();
        FormatList::new(flags, entries)
            .to_frame()
            .unwrap()
            .encode()
            .unwrap()
    }

    fn encode_video(pts_seconds: f32, data: Vec<u8>) -> Vec<u8> {
        VideoFrame::new(pts_seconds, data)
            .unwrap()
            .to_frame()
            .unwrap()
            .encode()
            .unwrap()
    }

    fn encode_audio(opus: Vec<u8>) -> Vec<u8> {
        AudioFrame::new(opus).to_frame().unwrap().encode().unwrap()
    }

    fn read_handshake(stream: &mut TcpStream) -> FormatSelect {
        let mut buf = FrameBuffer::new();
        let mut rbuf = [0u8; 4096];
        let mut saw_hc = false;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            match stream.read(&mut rbuf) {
                Ok(0) => break,
                Ok(n) => {
                    buf.push(&rbuf[..n]).unwrap();
                    while let Some(f) = buf.pop_frame().unwrap() {
                        match f.msg_type {
                            0x11 => saw_hc = true,
                            0x0b => {
                                assert!(saw_hc, "0x0b arrived before 0x11");
                                return FormatSelect::from_frame(&f).unwrap();
                            }
                            other => panic!("unexpected host frame 0x{other:02x} before media"),
                        }
                    }
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
        }
        panic!("host handshake not received");
    }

    fn read_acks(stream: &mut TcpStream, expected: usize) -> Vec<TimingAck> {
        let mut buf = FrameBuffer::new();
        let mut rbuf = [0u8; 4096];
        let mut acks = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(3);
        while acks.len() < expected && Instant::now() < deadline {
            match stream.read(&mut rbuf) {
                Ok(0) => break,
                Ok(n) => {
                    buf.push(&rbuf[..n]).unwrap();
                    while let Some(f) = buf.pop_frame().unwrap() {
                        if f.msg_type == 0x09 {
                            acks.push(TimingAck::from_frame(&f).unwrap());
                        }
                    }
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
        }
        acks
    }

    fn assert_no_handshake(stream: &mut TcpStream, wait: Duration) {
        let mut buf = FrameBuffer::new();
        let mut rbuf = [0u8; 4096];
        let deadline = Instant::now() + wait;
        while Instant::now() < deadline {
            match stream.read(&mut rbuf) {
                Ok(0) => break,
                Ok(n) => {
                    buf.push(&rbuf[..n]).unwrap();
                    if let Some(f) = buf.pop_frame().unwrap() {
                        panic!(
                            "host sent frame 0x{:02x} even though decoder init failed",
                            f.msg_type
                        );
                    }
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => break,
            }
        }
    }

    fn temp_dump_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "phone-as-webcam-host-{label}-{}-{nanos}",
            std::process::id()
        ))
    }

    fn annexb_config() -> Vec<u8> {
        vec![
            0, 0, 0, 1, 0x67, 0x64, 0x00, 0x0a, 0, 0, 0, 1, 0x68, 0xee, 0x06,
        ]
    }

    fn h264_unit(nal_header: u8, tail: &[u8]) -> Vec<u8> {
        let mut out = vec![0, 0, 0, 1, nal_header];
        out.extend_from_slice(tail);
        out
    }

    fn video_chunk(pts_seconds: f32, data: Vec<u8>) -> VideoChunk {
        let info = classify_access_unit(Codec::H264, &data);
        VideoChunk {
            pts_seconds,
            data,
            info,
            received_at: Instant::now(),
            trace: None,
        }
    }

    fn traced_video_chunk(pts_seconds: f32, data: Vec<u8>, id: u64) -> VideoChunk {
        let info = classify_access_unit(Codec::H264, &data);
        let rx_at = Instant::now();
        let enqueued_at = Instant::now();
        VideoChunk {
            pts_seconds,
            data,
            info,
            received_at: enqueued_at,
            trace: Some(FrameTrace::new(id, rx_at, enqueued_at)),
        }
    }

    #[derive(Default)]
    struct MockState {
        decode_calls: Vec<f32>,
        reset_calls: u32,
        flush_calls: u32,
        fail_pts: Option<f32>,
        flush_frames: usize,
        flush_error: bool,
        audio_decode_calls: u32,
        /// Frame dimensions returned by the mock decoder (0 => 2x2 default).
        frame_width: u32,
        frame_height: u32,
    }

    fn mock_frame(
        pts_seconds: f32,
        received_at: Instant,
        width: u32,
        height: u32,
        trace: Option<FrameTrace>,
    ) -> DecodedVideoFrame {
        let (w, h) = if width == 0 || height == 0 {
            (2, 2)
        } else {
            (width, height)
        };
        let len = (w as usize) * (h as usize) * 3 / 2;
        DecodedVideoFrame {
            pts_seconds,
            received_at,
            width: w,
            height: h,
            format: PixelFormat::Nv12,
            data: vec![0xABu8; len],
            trace,
        }
    }

    fn unique_shm_name(label: &str) -> String {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        format!(
            "phone_as_webcam_host_{label}_{}_{nanos}",
            std::process::id()
        )
    }

    struct MockFactory {
        state: Arc<Mutex<MockState>>,
        video_error: Option<String>,
        audio_error: Option<String>,
    }

    impl MockFactory {
        fn new(state: Arc<Mutex<MockState>>) -> Self {
            Self {
                state,
                video_error: None,
                audio_error: None,
            }
        }
    }

    struct MockVideoDecoder {
        state: Arc<Mutex<MockState>>,
    }

    impl VideoDecoder for MockVideoDecoder {
        fn decode(
            &mut self,
            _codec: Codec,
            unit: &EncodedVideoUnit,
        ) -> Result<Vec<DecodedVideoFrame>, String> {
            let mut state = self.state.lock().unwrap();
            state.decode_calls.push(unit.pts_seconds);
            if state.fail_pts == Some(unit.pts_seconds) {
                state.fail_pts = None;
                return Err("mock decode failure".to_owned());
            }
            Ok(vec![mock_frame(
                unit.pts_seconds,
                unit.received_at,
                state.frame_width,
                state.frame_height,
                unit.trace,
            )])
        }

        fn flush(&mut self) -> Result<Vec<DecodedVideoFrame>, String> {
            let mut state = self.state.lock().unwrap();
            state.flush_calls += 1;
            if state.flush_error {
                return Err("mock flush failure".to_owned());
            }
            let count = state.flush_frames;
            let (width, height) = (state.frame_width, state.frame_height);
            Ok((0..count)
                .map(|_| {
                    let now = Instant::now();
                    // A real decoder flush may return buffers carrying input
                    // traces; the worker must strip those before delivery.
                    mock_frame(
                        99.0,
                        now,
                        width,
                        height,
                        Some(FrameTrace::new(9_999, now, now)),
                    )
                })
                .collect())
        }

        fn reset(&mut self) {
            self.state.lock().unwrap().reset_calls += 1;
        }
    }

    struct MockAudioDecoder {
        state: Arc<Mutex<MockState>>,
    }

    impl AudioDecoder for MockAudioDecoder {
        fn decode(&mut self, _opus: &[u8]) -> Result<Vec<i16>, String> {
            self.state.lock().unwrap().audio_decode_calls += 1;
            Ok(vec![1, -1])
        }

        fn reset(&mut self) {}
    }

    impl DecoderFactory for MockFactory {
        fn create_video(
            &self,
            _codec: Codec,
            _width: u32,
            _height: u32,
        ) -> Result<Box<dyn VideoDecoder>, String> {
            if let Some(error) = &self.video_error {
                return Err(error.clone());
            }
            Ok(Box::new(MockVideoDecoder {
                state: Arc::clone(&self.state),
            }))
        }

        fn create_audio(&self) -> Result<Box<dyn AudioDecoder>, String> {
            if let Some(error) = &self.audio_error {
                return Err(error.clone());
            }
            Ok(Box::new(MockAudioDecoder {
                state: Arc::clone(&self.state),
            }))
        }
    }

    #[test]
    fn loopback_hevc_codec_handshake_and_decode() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            s.write_all(&encode_device()).unwrap();
            s.write_all(&encode_formats(FLAG_AUDIO_AVAILABLE, &[(1280, 720, 30.0)]))
                .unwrap();
            let fs = read_handshake(&mut s);
            assert_eq!(fs.codec, Codec::Hevc);
            let mut config = Vec::new();
            config.extend_from_slice(&[0, 0, 0, 1, 0x40, 0x01, 0x0c]); // VPS
            config.extend_from_slice(&[0, 0, 0, 1, 0x42, 0x01, 0x01]); // SPS
            config.extend_from_slice(&[0, 0, 0, 1, 0x44, 0x01, 0xc0]); // PPS
            s.write_all(&encode_video(0.9, config)).unwrap();
            s.write_all(&encode_video(1.0, h264_unit(0x26, &[0x01, 0xaf])))
                .unwrap();
            s.write_all(&encode_video(1.033, h264_unit(0x02, &[0x01, 0x9a])))
                .unwrap();
            let acks = read_acks(&mut s, 2);
            assert_eq!(acks.len(), 2);
        });
        let state = Arc::new(Mutex::new(MockState::default()));
        let factory: Arc<dyn DecoderFactory> = Arc::new(MockFactory::new(Arc::clone(&state)));
        let mut cfg = base_cfg();
        cfg.connect = addr.to_string();
        cfg.codec_raw = 2;
        cfg.seconds = Some(5);
        cfg.read_timeout_ms = 50;
        let summary = run_session_with_factory(&cfg, factory).unwrap();
        server.join().unwrap();
        assert_eq!(
            summary.selected.as_ref().map(|s| s.selection.codec),
            Some(Codec::Hevc)
        );
        assert_eq!(summary.stats.video_decoded, 2);
        assert_eq!(summary.stats.video_decode_errors, 0);
        assert_eq!(summary.worker_errors.len(), 0);
        assert_eq!(state.lock().unwrap().decode_calls, vec![1.0, 1.033]);
    }

    #[test]
    fn decoder_factory_init_failures_prevent_handshake_and_dump_files() {
        for (label, video_error, audio_error, expected) in [
            (
                "video-init",
                Some("mock video init failed"),
                None,
                "mock video init failed",
            ),
            (
                "audio-init",
                None,
                Some("mock audio init failed"),
                "mock audio init failed",
            ),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let dir = temp_dump_dir(label);
            let server = thread::spawn(move || {
                let (mut s, _) = listener.accept().unwrap();
                s.set_read_timeout(Some(Duration::from_millis(100)))
                    .unwrap();
                s.write_all(&encode_device()).unwrap();
                s.write_all(&encode_formats(FLAG_AUDIO_AVAILABLE, &[(1280, 720, 30.0)]))
                    .unwrap();
                assert_no_handshake(&mut s, Duration::from_millis(600));
            });

            let state = Arc::new(Mutex::new(MockState::default()));
            let factory: Arc<dyn DecoderFactory> = Arc::new(MockFactory {
                state: Arc::clone(&state),
                video_error: video_error.map(str::to_owned),
                audio_error: audio_error.map(str::to_owned),
            });
            let mut cfg = base_cfg();
            cfg.connect = addr.to_string();
            cfg.dump_dir = Some(dir.clone());
            cfg.seconds = Some(5);
            cfg.read_timeout_ms = 50;
            let err = run_session_with_factory(&cfg, factory).unwrap_err();
            server.join().unwrap();
            match err {
                HostError::Protocol(message) => {
                    assert_eq!(message, expected);
                }
                other => panic!("[{label}] expected protocol error, got {other}"),
            }
            assert_eq!(state.lock().unwrap().decode_calls.len(), 0);
            assert!(!dir.join("video.h264").exists());
            assert!(!dir.join("audio_opus.bin").exists());
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn loopback_skips_to_idr_after_decode_error_and_flushes_at_teardown() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            s.write_all(&encode_device()).unwrap();
            s.write_all(&encode_formats(FLAG_AUDIO_AVAILABLE, &[(1280, 720, 30.0)]))
                .unwrap();
            let fs = read_handshake(&mut s);
            assert_eq!((fs.width, fs.height), (1280, 720));

            let frames = vec![
                (0.90, annexb_config()),
                (0.95, h264_unit(0x06, &[0x05, 0x01, 0xaa])), // SEI-only Other AU
                (1.00, h264_unit(0x65, &[0xb8, 0x40])),       // IDR
                (1.10, h264_unit(0x41, &[0x9a, 0x11])),       // P (fails in mock)
                (1.20, h264_unit(0x41, &[0x9a, 0x22])),       // skipped
                (1.30, h264_unit(0x41, &[0x9a, 0x33])),       // skipped
                (1.40, h264_unit(0x65, &[0xb8, 0x50])),       // recovery IDR
                (1.50, h264_unit(0x41, &[0x9a, 0x44])),       // P after recovery
            ];
            for (pts, data) in frames {
                s.write_all(&encode_video(pts, data)).unwrap();
            }
            let acks = read_acks(&mut s, 7);
            assert_eq!(
                acks.iter().map(|a| a.echo_ts).collect::<Vec<_>>(),
                vec![0.95, 1.00, 1.10, 1.20, 1.30, 1.40, 1.50]
            );
        });

        let state = Arc::new(Mutex::new(MockState {
            fail_pts: Some(1.10),
            flush_frames: 1,
            ..MockState::default()
        }));
        let factory: Arc<dyn DecoderFactory> = Arc::new(MockFactory::new(Arc::clone(&state)));
        let mut cfg = base_cfg();
        cfg.connect = addr.to_string();
        cfg.seconds = Some(5);
        cfg.read_timeout_ms = 50;
        let summary = run_session_with_factory(&cfg, factory).unwrap();
        server.join().unwrap();
        let mock = state.lock().unwrap();
        assert_eq!(mock.decode_calls, vec![1.00, 1.10, 1.40, 1.50]);
        assert_eq!(mock.reset_calls, 1);
        assert_eq!(mock.flush_calls, 1);
        assert_eq!(summary.stop_reason, StopReason::PeerClosed);
        assert_eq!(summary.stats.video_processed, 8);
        assert_eq!(summary.stats.video_skipped, 3); // Other + two skipped P frames
        assert_eq!(summary.stats.video_decode_errors, 1);
        assert_eq!(summary.stats.video_decoded, 4); // 3 decoded + 1 flushed
        assert_eq!(summary.stats.video_dropped_acks, 3);
        assert_eq!(summary.stats.acks_sent, 7);
        assert_eq!(summary.worker_errors.len(), 0);
    }

    #[test]
    fn loopback_reports_flush_error_but_flushes_healthy_decoder() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            s.write_all(&encode_device()).unwrap();
            s.write_all(&encode_formats(1, &[(1280, 720, 30.0)]))
                .unwrap();
            let _ = read_handshake(&mut s);
            s.write_all(&encode_video(0.9, annexb_config())).unwrap();
            s.write_all(&encode_video(1.0, h264_unit(0x65, &[0xb8, 0x40])))
                .unwrap();
            let acks = read_acks(&mut s, 1);
            assert_eq!(acks[0].echo_ts, 1.0);
        });

        let state = Arc::new(Mutex::new(MockState {
            flush_error: true,
            ..MockState::default()
        }));
        let factory: Arc<dyn DecoderFactory> = Arc::new(MockFactory::new(Arc::clone(&state)));
        let mut cfg = base_cfg();
        cfg.connect = addr.to_string();
        cfg.seconds = Some(5);
        cfg.read_timeout_ms = 50;
        let summary = run_session_with_factory(&cfg, factory).unwrap();
        server.join().unwrap();
        let mock = state.lock().unwrap();
        assert_eq!(mock.flush_calls, 1);
        assert_eq!(summary.stats.video_decode_errors, 1);
        assert_eq!(summary.stats.video_decoded, 1);
        assert_eq!(summary.worker_errors.len(), 0);
    }

    #[test]
    fn loopback_skips_flush_after_unrecovered_decode_error() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            s.write_all(&encode_device()).unwrap();
            s.write_all(&encode_formats(1, &[(1280, 720, 30.0)]))
                .unwrap();
            let _ = read_handshake(&mut s);
            s.write_all(&encode_video(0.9, annexb_config())).unwrap();
            s.write_all(&encode_video(1.0, h264_unit(0x65, &[0xb8, 0x40])))
                .unwrap();
            s.write_all(&encode_video(1.1, h264_unit(0x41, &[0x9a, 0x11])))
                .unwrap();
            let acks = read_acks(&mut s, 2);
            assert_eq!(acks.len(), 2);
        });

        let state = Arc::new(Mutex::new(MockState {
            fail_pts: Some(1.1),
            flush_frames: 3,
            ..MockState::default()
        }));
        let factory: Arc<dyn DecoderFactory> = Arc::new(MockFactory::new(Arc::clone(&state)));
        let mut cfg = base_cfg();
        cfg.connect = addr.to_string();
        cfg.seconds = Some(5);
        cfg.read_timeout_ms = 50;
        let summary = run_session_with_factory(&cfg, factory).unwrap();
        server.join().unwrap();
        let mock = state.lock().unwrap();
        assert_eq!(mock.decode_calls, vec![1.0, 1.1]);
        assert_eq!(mock.flush_calls, 0);
        assert_eq!(summary.stats.video_decode_errors, 1);
        assert_eq!(summary.stats.video_decoded, 1);
        assert_eq!(summary.worker_errors.len(), 0);
    }

    #[test]
    fn video_worker_receive_mode_overflow_resets_decoder_before_next_idr() {
        use crate::queue::PushResult;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = TcpStream::connect(addr).unwrap();
        let (_server_side, _) = listener.accept().unwrap();
        let (tx, tx_join) = spawn_writer(client);
        let tx_keep = tx.clone();

        // Receive-ack mode: queue suppresses DropAck markers but must still emit
        // Reset on overflow so the worker resets before the next IDR.
        let queue = Arc::new(VideoQueue::new_with_drop_acks(100, false));
        assert_eq!(
            queue.push(video_chunk(0.5, annexb_config())),
            PushResult::Pushed
        );
        assert_eq!(
            queue.push(video_chunk(1.0, h264_unit(0x65, &[0xb8, 0x40]))),
            PushResult::Pushed
        );
        assert_eq!(
            queue.push(video_chunk(1.1, h264_unit(0x41, &[0u8; 200]))),
            PushResult::OverflowEvicted
        );
        assert_eq!(
            queue.push(video_chunk(1.2, h264_unit(0x41, &[0x9a, 0x22]))),
            PushResult::DroppedUntilIdr
        );
        assert_eq!(
            queue.push(video_chunk(2.0, h264_unit(0x65, &[0xb8, 0x50]))),
            PushResult::Pushed
        );
        assert_eq!(
            queue.push(video_chunk(2.1, h264_unit(0x41, &[0x9a, 0x33]))),
            PushResult::Pushed
        );

        let state = Arc::new(Mutex::new(MockState::default()));
        let decoder: Box<dyn VideoDecoder> = Box::new(MockVideoDecoder {
            state: Arc::clone(&state),
        });
        let shared_stats = Arc::new(Stats::default());
        let worker_queue = Arc::clone(&queue);
        let worker_stats = Arc::clone(&shared_stats);
        let worker = thread::spawn(move || {
            video_worker(
                worker_queue,
                tx,
                AckMode::Receive,
                Codec::H264,
                decoder,
                None,
                worker_stats,
                None,
                None,
                None,
            )
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if state.lock().unwrap().decode_calls.len() >= 2 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "worker did not decode expected frames"
            );
            thread::sleep(Duration::from_millis(5));
        }
        queue.close();
        assert!(worker.join().unwrap().is_ok());
        tx_keep.close();
        assert!(tx_join.join().is_ok());

        let mock = state.lock().unwrap();
        assert_eq!(mock.decode_calls, vec![2.0, 2.1]);
        assert_eq!(mock.reset_calls, 1);
        assert_eq!(mock.flush_calls, 1);
        let snapshot = shared_stats.snapshot();
        assert_eq!(snapshot.video_processed, 3); // config + IDR2 + P3 (IDR1 evicted)
        assert_eq!(snapshot.video_skipped, 0);
        assert_eq!(snapshot.video_decoded, 2);
        assert_eq!(snapshot.video_dropped_acks, 0);
        assert_eq!(snapshot.acks_sent, 0);
    }

    #[test]
    fn native_factory_loopback_decodes_synthetic_h264_and_opus() {
        use audiopus::{
            coder::Encoder as OpusEncoder,
            Application,
            Channels,
            SampleRate,
        };
        use openh264::{
            encoder::Encoder as H264Encoder,
            formats::YUVBuffer,
        };

        let mut h264_encoder = H264Encoder::new().unwrap();
        let mut h264_frames = Vec::new();
        for _ in 0..2 {
            let yuv = YUVBuffer::new(64, 64);
            let stream = h264_encoder.encode(&yuv).unwrap();
            let mut bytes = Vec::new();
            stream.write_vec(&mut bytes);
            assert_ne!(bytes.len(), 0);
            h264_frames.push(bytes);
        }
        let opus_encoder =
            OpusEncoder::new(SampleRate::Hz48000, Channels::Mono, Application::Audio).unwrap();
        let pcm = vec![0i16; 960];
        let mut out = vec![0u8; 4000];
        let mut opus_packets = Vec::new();
        for _ in 0..2 {
            let n = opus_encoder.encode(&pcm, &mut out).unwrap();
            assert!(n > 0);
            opus_packets.push(out[..n].to_vec());
        }

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            s.write_all(&encode_device()).unwrap();
            s.write_all(&encode_formats(FLAG_AUDIO_AVAILABLE, &[(64, 64, 30.0)]))
                .unwrap();
            let fs = read_handshake(&mut s);
            assert_eq!((fs.width, fs.height), (64, 64));
            assert_eq!(fs.codec, Codec::H264);
            assert!(fs.audio_enable);
            for (i, bytes) in h264_frames.into_iter().enumerate() {
                let pts = [1.0_f32, 1.033][i];
                s.write_all(&encode_video(pts, bytes)).unwrap();
            }
            for packet in opus_packets {
                s.write_all(&encode_audio(packet)).unwrap();
            }
            let acks = read_acks(&mut s, 2);
            assert_eq!(acks.len(), 2);
            // Keep the connection open until the host's 1-second session
            // deadline closes it, so the audio worker has ample time to drain
            // both Opus packets without a fixed sleep race.
            let mut rbuf = [0u8; 256];
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                match s.read(&mut rbuf) {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                    Err(_) => break,
                }
            }
        });

        let mut cfg = base_cfg();
        cfg.connect = addr.to_string();
        cfg.decoder = DecoderKind::Native;
        cfg.codec_raw = 1;
        cfg.audio = true;
        cfg.seconds = Some(1);
        cfg.read_timeout_ms = 50;
        let summary = run_session(&cfg).unwrap();
        server.join().unwrap();
        assert_eq!(summary.stop_reason, StopReason::SecondsElapsed);
        assert_eq!(summary.stats.video_rx, 2);
        assert_eq!(summary.stats.video_decoded, 2);
        assert_eq!(summary.stats.video_decode_errors, 0);
        assert_eq!(summary.stats.audio_rx, 2);
        assert_eq!(summary.stats.audio_decoded, 2);
        assert_eq!(summary.stats.audio_samples, 1920);
        assert_eq!(summary.stats.audio_decode_errors, 0);
        assert_eq!(summary.worker_errors.len(), 0);
        assert!(summary.video_sink_name.is_none());
        assert!(summary.audio_output.is_none());
    }

    #[test]
    fn decoded_frame_queue_fifo_drop_newest_and_delivery_counters() {
        let queue = Arc::new(DecodedFrameQueue::new(2));
        let frame = |pts: f32| mock_frame(pts, Instant::now(), 2, 2, None);
        assert!(queue.try_push(frame(1.0)));
        assert!(queue.try_push(frame(2.0)));
        // Full: newest incoming frame is dropped, FIFO order preserved.
        assert!(!queue.try_push(frame(3.0)));

        let stats = Stats::default();
        let one = Arc::new(DecodedFrameQueue::new(1));
        deliver_decoded_frames(vec![frame(4.0), frame(5.0)], Some(&one), &stats, None);
        assert_eq!(stats.snapshot().video_dropped_sink, 1);
        assert_eq!(one.pop(Duration::from_millis(5)).unwrap().pts_seconds, 4.0);
        one.close();
        assert!(one.pop(Duration::from_millis(5)).is_none());

        queue.close();
        assert!(!queue.try_push(frame(6.0)));
        // Close drains already-queued frames then returns None.
        assert_eq!(
            queue.pop(Duration::from_millis(5)).unwrap().pts_seconds,
            1.0
        );
        assert_eq!(
            queue.pop(Duration::from_millis(5)).unwrap().pts_seconds,
            2.0
        );
        assert!(queue.pop(Duration::from_millis(5)).is_none());
    }

    #[test]
    fn video_sink_loop_publishes_to_shm_and_resizes_on_new_geometry() {
        let name = unique_shm_name("sinkloop");
        let publisher = ShmFramePublisher::create(&name, 64, 48).unwrap();
        let mut reader = ShmFrameReader::open(&name).unwrap();
        let queue = Arc::new(DecodedFrameQueue::new(3));
        let stats = Arc::new(Stats::default());
        let sink_queue = Arc::clone(&queue);
        let sink_stats = Arc::clone(&stats);
        let sink_name = name.clone();
        let worker = thread::spawn(move || {
            video_sink_loop(
                sink_queue, publisher, sink_name, sink_stats, None, None, None,
            );
        });

        let slot_size = 64 * 48 * 3 / 2;
        let frame1: Vec<u8> = (0..slot_size)
            .map(|i| u8::try_from(i % 251).unwrap())
            .collect();
        assert!(queue.try_push(DecodedVideoFrame {
            pts_seconds: 1.0,
            received_at: Instant::now(),
            width: 64,
            height: 48,
            format: PixelFormat::Nv12,
            data: frame1.clone(),
            trace: None,
        }));
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut first = None;
        while Instant::now() < deadline && first.is_none() {
            if let Some(pair) = reader.read_latest().unwrap() {
                first = Some(pair);
            } else {
                thread::sleep(Duration::from_millis(2));
            }
        }
        let (info, data) = first.expect("first frame not published");
        assert_eq!(info.seq, 1);
        assert_eq!((info.width, info.height), (64, 48));
        assert_eq!(data, frame1);

        // Mid-stream geometry change: sink recreates the named mapping with the
        // new dimensions; the old reader must release its lock before reopening.
        drop(reader);
        let new_slot_size = 32 * 24 * 3 / 2;
        let frame2: Vec<u8> = (0..new_slot_size)
            .map(|i| u8::try_from((i * 3) % 251).unwrap())
            .collect();
        assert!(queue.try_push(DecodedVideoFrame {
            pts_seconds: 2.0,
            received_at: Instant::now(),
            width: 32,
            height: 24,
            format: PixelFormat::Nv12,
            data: frame2.clone(),
            trace: None,
        }));
        let mut reopened = None;
        let mut buf = Vec::new();
        while Instant::now() < deadline {
            if let Ok(mut new_reader) = ShmFrameReader::open(&name) {
                if new_reader.layout().width == 32 {
                    if let Some(info) = new_reader.read_into(&mut buf).unwrap() {
                        reopened = Some((new_reader, info));
                        break;
                    }
                }
            }
            thread::sleep(Duration::from_millis(2));
        }
        let (_new_reader, latest) = reopened.expect("resized mapping not published");
        assert_eq!(latest.seq, 1);
        assert_eq!((latest.width, latest.height), (32, 24));
        assert_eq!(buf, frame2);
        queue.close();
        worker.join().unwrap();
        let snapshot = stats.snapshot();
        assert_eq!(snapshot.video_published, 2);
        assert_eq!(snapshot.video_publish_errors, 0);
        assert_eq!(snapshot.video_sink_resizes, 1);
    }

    #[cfg(windows)]
    #[test]
    fn video_sink_loop_mirrors_to_cross_session_file_shm() {
        let dir = std::env::temp_dir().join(unique_shm_name("crossdir"));
        std::fs::create_dir_all(&dir).unwrap();
        let name = unique_shm_name("crossmirror");
        let publisher = ShmFramePublisher::create(&name, 64, 48).unwrap();
        let mut reader = CrossSessionShmReader::open(&dir, &name).unwrap();
        let queue = Arc::new(DecodedFrameQueue::new(3));
        let stats = Arc::new(Stats::default());
        let sink_queue = Arc::clone(&queue);
        let sink_stats = stats;
        let sink_name = name;
        let sink_dir = dir.clone();
        let worker = thread::spawn(move || {
            video_sink_loop(
                sink_queue,
                publisher,
                sink_name,
                sink_stats,
                Some(sink_dir),
                None,
                None,
            );
        });

        let slot_size = 64 * 48 * 3 / 2;
        let frame1: Vec<u8> = (0..slot_size)
            .map(|i| u8::try_from((i * 5) % 251).unwrap())
            .collect();
        assert!(queue.try_push(DecodedVideoFrame {
            pts_seconds: 1.0,
            received_at: Instant::now(),
            width: 64,
            height: 48,
            format: PixelFormat::Nv12,
            data: frame1.clone(),
            trace: None,
        }));
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut first = None;
        while Instant::now() < deadline && first.is_none() {
            if let Some(pair) = reader.read_latest().unwrap() {
                first = Some(pair);
            } else {
                thread::sleep(Duration::from_millis(5));
            }
        }
        let (info, data) = first.expect("cross-session frame not mirrored");
        assert_eq!(info.seq, 1);
        assert_eq!((info.width, info.height), (64, 48));
        assert_eq!(data, frame1);

        // Resize mirrors at the new geometry too.
        let new_slot_size = 32 * 24 * 3 / 2;
        let frame2: Vec<u8> = (0..new_slot_size)
            .map(|i| u8::try_from((i * 7) % 251).unwrap())
            .collect();
        assert!(queue.try_push(DecodedVideoFrame {
            pts_seconds: 2.0,
            received_at: Instant::now(),
            width: 32,
            height: 24,
            format: PixelFormat::Nv12,
            data: frame2.clone(),
            trace: None,
        }));
        let mut resized = None;
        while Instant::now() < deadline {
            if let Some(pair) = reader.read_latest().unwrap() {
                if (pair.0.width, pair.0.height) == (32, 24) {
                    resized = Some(pair);
                    break;
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
        let (info, data) = resized.expect("resized cross-session frame not mirrored");
        assert_eq!(info.seq, 1);
        assert_eq!(data, frame2);
        queue.close();
        worker.join().unwrap();
        drop(reader);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loopback_shm_video_sink_publishes_decoded_frames() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let shm_name = unique_shm_name("loopback");
        let reader_seen = Arc::new(AtomicBool::new(false));
        let reader_flag = Arc::clone(&reader_seen);
        let reader_name = shm_name.clone();
        let reader = thread::spawn(move || -> Result<(), String> {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut reader = loop {
                match ShmFrameReader::open(&reader_name) {
                    Ok(reader) => break reader,
                    Err(e) => {
                        if Instant::now() >= deadline {
                            return Err(format!("reader open failed: {e}"));
                        }
                        thread::sleep(Duration::from_millis(5));
                    }
                }
            };
            let mut buf = Vec::new();
            loop {
                match reader.read_into(&mut buf) {
                    Ok(Some(info)) => {
                        if info.width == 64
                            && info.height == 48
                            && buf.len() == 64 * 48 * 3 / 2
                            && buf.iter().all(|&b| b == 0xAB)
                        {
                            reader_flag.store(true, Ordering::Release);
                            return Ok(());
                        }
                    }
                    Ok(None) => {}
                    Err(e) => return Err(format!("reader failed: {e}")),
                }
                if Instant::now() >= deadline {
                    return Err("reader did not observe a frame before timeout".to_owned());
                }
                thread::sleep(Duration::from_millis(2));
            }
        });
        let flag_for_server = reader_seen;
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            s.write_all(&encode_device()).unwrap();
            s.write_all(&encode_formats(FLAG_AUDIO_AVAILABLE, &[(64, 48, 30.0)]))
                .unwrap();
            let fs = read_handshake(&mut s);
            assert_eq!((fs.width, fs.height), (64, 48));
            s.write_all(&encode_video(0.9, annexb_config())).unwrap();
            s.write_all(&encode_video(1.0, h264_unit(0x65, &[0xb8, 0x40])))
                .unwrap();
            s.write_all(&encode_video(1.1, h264_unit(0x41, &[0x9a, 0x11])))
                .unwrap();
            let acks = read_acks(&mut s, 2);
            assert_eq!(acks.len(), 2);
            let deadline = Instant::now() + Duration::from_secs(2);
            while !flag_for_server.load(Ordering::Acquire) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            assert!(
                flag_for_server.load(Ordering::Acquire),
                "reader did not observe the published frame"
            );
        });
        let state = Arc::new(Mutex::new(MockState {
            frame_width: 64,
            frame_height: 48,
            ..MockState::default()
        }));
        let factory: Arc<dyn DecoderFactory> = Arc::new(MockFactory::new(state));
        let mut cfg = base_cfg();
        cfg.connect = addr.to_string();
        cfg.seconds = Some(5);
        cfg.read_timeout_ms = 50;
        cfg.decoder = DecoderKind::Native;
        cfg.video_sink = VideoSinkMode::Shm;
        cfg.shm_name = shm_name.clone();
        let summary = run_session_with_factory(&cfg, factory).unwrap();
        server.join().unwrap();
        reader.join().unwrap().unwrap();
        assert_eq!(summary.video_sink_name.as_deref(), Some(shm_name.as_str()));
        assert_eq!(summary.stats.video_decoded, 2);
        assert_eq!(summary.stats.video_published, 2);
        assert_eq!(summary.stats.video_publish_errors, 0);
        assert_eq!(summary.stats.video_dropped_sink, 0);
        assert_eq!(summary.worker_errors.len(), 0);
    }

    #[test]
    fn loopback_unavailable_audio_output_is_nonfatal() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            s.write_all(&encode_device()).unwrap();
            s.write_all(&encode_formats(FLAG_AUDIO_AVAILABLE, &[(1280, 720, 30.0)]))
                .unwrap();
            let _ = read_handshake(&mut s);
            s.write_all(&encode_video(0.9, annexb_config())).unwrap();
            s.write_all(&encode_video(1.0, h264_unit(0x65, &[0xb8, 0x40])))
                .unwrap();
            let acks = read_acks(&mut s, 1);
            assert_eq!(acks.len(), 1);
        });
        let state = Arc::new(Mutex::new(MockState::default()));
        let factory: Arc<dyn DecoderFactory> = Arc::new(MockFactory::new(state));
        let mut cfg = base_cfg();
        cfg.connect = addr.to_string();
        cfg.seconds = Some(5);
        cfg.read_timeout_ms = 50;
        cfg.decoder = DecoderKind::Native;
        cfg.audio = true;
        cfg.audio_output =
            AudioOutputMode::Device("__no_such_phone_as_webcam_audio_device__".to_owned());
        let summary = run_session_with_factory(&cfg, factory).unwrap();
        server.join().unwrap();
        assert_eq!(summary.stop_reason, StopReason::PeerClosed);
        assert_eq!(summary.stats.video_decoded, 1);
        assert!(summary.audio_output.is_none());
        assert_eq!(summary.worker_errors.len(), 0);
    }

    #[test]
    fn loopback_decoder_null_disables_default_sinks() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let shm_name = unique_shm_name("nullsinks");
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            s.write_all(&encode_device()).unwrap();
            s.write_all(&encode_formats(FLAG_AUDIO_AVAILABLE, &[(1280, 720, 30.0)]))
                .unwrap();
            let _ = read_handshake(&mut s);
            s.write_all(&encode_video(0.9, annexb_config())).unwrap();
            s.write_all(&encode_video(1.0, h264_unit(0x65, &[0xb8, 0x40])))
                .unwrap();
            let acks = read_acks(&mut s, 1);
            assert_eq!(acks.len(), 1);
        });
        let mut cfg = base_cfg();
        cfg.connect = addr.to_string();
        cfg.seconds = Some(5);
        cfg.read_timeout_ms = 50;
        cfg.decoder = DecoderKind::Null;
        cfg.audio = true;
        cfg.audio_output = AudioOutputMode::Default;
        cfg.video_sink = VideoSinkMode::Shm;
        cfg.shm_name = shm_name.clone();
        let summary = run_session(&cfg).unwrap();
        server.join().unwrap();
        assert_eq!(summary.stop_reason, StopReason::PeerClosed);
        assert_eq!(summary.stats.video_decoded, 1);
        assert!(summary.video_sink_name.is_none());
        assert!(summary.audio_output.is_none());
        assert_eq!(summary.stats.video_published, 0);
        assert_eq!(summary.stats.video_publish_errors, 0);
        assert_eq!(summary.worker_errors.len(), 0);
        assert!(ShmFrameReader::open(&shm_name).is_err());
    }

    #[test]
    fn loopback_shm_name_collision_is_nonfatal() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let shm_name = unique_shm_name("collision");
        let _existing = ShmFramePublisher::create(&shm_name, 64, 48).unwrap();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            s.write_all(&encode_device()).unwrap();
            s.write_all(&encode_formats(FLAG_AUDIO_AVAILABLE, &[(64, 48, 30.0)]))
                .unwrap();
            let _ = read_handshake(&mut s);
            s.write_all(&encode_video(0.9, annexb_config())).unwrap();
            s.write_all(&encode_video(1.0, h264_unit(0x65, &[0xb8, 0x40])))
                .unwrap();
            let acks = read_acks(&mut s, 1);
            assert_eq!(acks.len(), 1);
        });
        let state = Arc::new(Mutex::new(MockState {
            frame_width: 64,
            frame_height: 48,
            ..MockState::default()
        }));
        let factory: Arc<dyn DecoderFactory> = Arc::new(MockFactory::new(state));
        let mut cfg = base_cfg();
        cfg.connect = addr.to_string();
        cfg.seconds = Some(5);
        cfg.read_timeout_ms = 50;
        cfg.decoder = DecoderKind::Native;
        cfg.video_sink = VideoSinkMode::Shm;
        cfg.shm_name = shm_name;
        let summary = run_session_with_factory(&cfg, factory).unwrap();
        server.join().unwrap();
        assert_eq!(summary.stats.video_decoded, 1);
        assert!(summary.video_sink_name.is_none());
        assert_eq!(summary.stats.video_published, 0);
        assert_eq!(summary.stats.video_publish_errors, 0);
        assert_eq!(summary.worker_errors.len(), 0);
    }

    #[test]
    fn loopback_epoch_resync_on_backward_timestamp() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            s.write_all(&encode_device()).unwrap();
            s.write_all(&encode_formats(FLAG_AUDIO_AVAILABLE, &[(1280, 720, 30.0)]))
                .unwrap();
            let _ = read_handshake(&mut s);
            let frames = vec![
                (0.9, annexb_config()),
                (5.0, h264_unit(0x65, &[0xb8, 0x40])),
                (5.033, h264_unit(0x41, &[0x9a, 0x11])),
                // Backward timestamp jump marks a new encoder epoch; this P
                // frame must be skipped and the following IDR decoded fresh.
                (0.05, h264_unit(0x41, &[0x9a, 0x22])),
                (0.1, h264_unit(0x65, &[0xb8, 0x50])),
                (0.133, h264_unit(0x41, &[0x9a, 0x33])),
            ];
            for (pts, data) in frames {
                s.write_all(&encode_video(pts, data)).unwrap();
            }
            let acks = read_acks(&mut s, 5);
            assert_eq!(
                acks.iter().map(|a| a.echo_ts).collect::<Vec<_>>(),
                vec![5.0, 5.033, 0.05, 0.1, 0.133]
            );
        });
        let state = Arc::new(Mutex::new(MockState::default()));
        let factory: Arc<dyn DecoderFactory> = Arc::new(MockFactory::new(Arc::clone(&state)));
        let mut cfg = base_cfg();
        cfg.connect = addr.to_string();
        cfg.seconds = Some(5);
        cfg.read_timeout_ms = 50;
        let summary = run_session_with_factory(&cfg, factory).unwrap();
        server.join().unwrap();
        let mock = state.lock().unwrap();
        assert_eq!(mock.decode_calls, vec![5.0, 5.033, 0.1, 0.133]);
        assert_eq!(mock.reset_calls, 1);
        assert_eq!(mock.flush_calls, 1);
        assert_eq!(summary.stats.video_epoch_resets, 1);
        assert_eq!(summary.stats.video_skipped, 1);
        assert_eq!(summary.stats.video_decoded, 4);
        assert_eq!(summary.stats.video_processed, 6);
        assert_eq!(summary.stats.video_dropped_acks, 1);
        assert_eq!(summary.stats.acks_sent, 5);
        assert_eq!(summary.worker_errors.len(), 0);
    }

    #[test]
    fn loopback_epoch_resync_on_parameter_set_changes() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            s.write_all(&encode_device()).unwrap();
            s.write_all(&encode_formats(FLAG_AUDIO_AVAILABLE, &[(1280, 720, 30.0)]))
                .unwrap();
            let _ = read_handshake(&mut s);
            let mut config_v2 = Vec::new();
            config_v2.extend_from_slice(&[0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1e]);
            config_v2.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xee, 0x06]);
            let mut idr_new_params = Vec::new();
            idr_new_params.extend_from_slice(&[0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1f]);
            idr_new_params.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xee, 0x3c, 0x80]);
            idr_new_params.extend_from_slice(&h264_unit(0x65, &[0xb8, 0x60]));
            let frames = vec![
                (0.9, annexb_config()),
                (1.0, h264_unit(0x65, &[0xb8, 0x40])),
                (1.033, h264_unit(0x41, &[0x9a, 0x11])),
                // Config-only parameter-set change starts a new epoch; the
                // following P frame must wait for an IDR.
                (1.05, config_v2),
                (1.066, h264_unit(0x41, &[0x9a, 0x22])),
                (1.1, h264_unit(0x65, &[0xb8, 0x50])),
                (1.133, h264_unit(0x41, &[0x9a, 0x33])),
                // An IDR carrying new parameter sets also starts a new epoch
                // and resets the decoder before decoding that IDR.
                (1.2, idr_new_params),
                (1.233, h264_unit(0x41, &[0x9a, 0x44])),
            ];
            for (pts, data) in frames {
                s.write_all(&encode_video(pts, data)).unwrap();
            }
            let acks = read_acks(&mut s, 7);
            assert_eq!(
                acks.iter().map(|a| a.echo_ts).collect::<Vec<_>>(),
                vec![1.0, 1.033, 1.066, 1.1, 1.133, 1.2, 1.233]
            );
        });
        let state = Arc::new(Mutex::new(MockState::default()));
        let factory: Arc<dyn DecoderFactory> = Arc::new(MockFactory::new(Arc::clone(&state)));
        let mut cfg = base_cfg();
        cfg.connect = addr.to_string();
        cfg.seconds = Some(5);
        cfg.read_timeout_ms = 50;
        let summary = run_session_with_factory(&cfg, factory).unwrap();
        server.join().unwrap();
        let mock = state.lock().unwrap();
        assert_eq!(mock.decode_calls, vec![1.0, 1.033, 1.1, 1.133, 1.2, 1.233]);
        assert_eq!(mock.reset_calls, 2);
        assert_eq!(mock.flush_calls, 1);
        assert_eq!(summary.stats.video_epoch_resets, 2);
        assert_eq!(summary.stats.video_skipped, 1);
        assert_eq!(summary.stats.video_decoded, 6);
        assert_eq!(summary.stats.video_processed, 9);
        assert_eq!(summary.stats.video_dropped_acks, 1);
        assert_eq!(summary.stats.acks_sent, 7);
        assert_eq!(summary.worker_errors.len(), 0);
    }

    #[test]
    fn loopback_ui_bridge_preview_snapshot_and_controls() {
        use phone_as_webcam_proto::{
            Button,
            CameraList,
            FocusAction,
            FocusPoint,
            BUTTON_BATTERY,
            BUTTON_ZOOM,
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            s.write_all(&encode_device()).unwrap();
            let cameras = CameraList::new(1, vec!["Back".to_owned(), "Front".to_owned()])
                .to_frame()
                .unwrap()
                .encode()
                .unwrap();
            s.write_all(&cameras).unwrap();
            s.write_all(&encode_formats(FLAG_AUDIO_AVAILABLE, &[(64, 48, 30.0)]))
                .unwrap();
            let _ = read_handshake(&mut s);

            s.write_all(&encode_video(0.9, annexb_config())).unwrap();
            s.write_all(&encode_video(1.0, h264_unit(0x65, &[0xb8, 0x40])))
                .unwrap();
            s.write_all(&encode_video(1.033, h264_unit(0x41, &[0x9a, 0x11])))
                .unwrap();
            // Valid battery, then two invalid values that must be ignored, then
            // an unrelated control that must not overwrite the battery state.
            for (button, bits) in [
                (BUTTON_BATTERY, 87_u32),
                (BUTTON_BATTERY, 101),
                (BUTTON_BATTERY, u32::MAX),
                (BUTTON_ZOOM, 50),
            ] {
                s.write_all(
                    &Button::new(button, bits)
                        .to_frame()
                        .unwrap()
                        .encode()
                        .unwrap(),
                )
                .unwrap();
            }

            let mut buf = FrameBuffer::new();
            let mut rbuf = [0u8; 4096];
            let mut acks = 0usize;
            let mut button = None;
            let mut focus = None;
            let mut format = None;
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline
                && (acks < 2 || button.is_none() || focus.is_none() || format.is_none())
            {
                match s.read(&mut rbuf) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.push(&rbuf[..n]).unwrap();
                        while let Some(f) = buf.pop_frame().unwrap() {
                            match f.msg_type {
                                0x09 => acks += 1,
                                0x10 => button = Some(Button::from_frame(&f).unwrap()),
                                0x12 => focus = Some(FocusPoint::from_frame(&f).unwrap()),
                                0x0b => format = Some(FormatSelect::from_frame(&f).unwrap()),
                                _ => {}
                            }
                        }
                    }
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                    Err(_) => break,
                }
            }
            let button = button.expect("button command not received");
            assert_eq!(button.button, 4);
            assert_eq!(button.raw_value(), 37);
            let focus = focus.expect("focus command not received");
            assert_eq!(focus.action, FocusAction::TapLock);
            assert!((focus.x - 0.25).abs() < 1e-6);
            assert!((focus.y - 0.75).abs() < 1e-6);
            let format = format.expect("format change not received");
            assert_eq!((format.width, format.height), (32, 24));
            assert!((format.fps - 24.0).abs() < 1e-6);
            assert_eq!(format.codec, Codec::H264);
            assert!(format.audio_enable);
            assert!(acks >= 2, "expected at least 2 acks, got {acks}");
        });

        let state = Arc::new(Mutex::new(MockState {
            frame_width: 64,
            frame_height: 48,
            ..MockState::default()
        }));
        let factory: Arc<dyn DecoderFactory> = Arc::new(MockFactory::new(state));
        let (handle, runtime) = ui::new_ui_session(addr.to_string());
        let mut cfg = base_cfg();
        cfg.connect = addr.to_string();
        cfg.seconds = Some(5);
        cfg.read_timeout_ms = 50;
        let runner = thread::spawn(move || run_session_ui_with_factory(&cfg, factory, runtime));

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut snapshot = handle.snapshot();
        while snapshot.peer_name.is_none() || snapshot.formats.is_empty() {
            assert!(Instant::now() < deadline, "UI snapshot not populated");
            thread::sleep(Duration::from_millis(5));
            snapshot = handle.snapshot();
        }
        assert_eq!(snapshot.peer_name.as_deref(), Some("TestPhone"));
        assert_eq!(snapshot.formats.len(), 1);
        assert_eq!(
            snapshot.cameras,
            vec!["Back".to_owned(), "Front".to_owned()]
        );
        assert_eq!(snapshot.camera_index, 1);

        let mut preview = None;
        while preview.is_none() {
            assert!(Instant::now() < deadline, "UI preview frame not published");
            preview = handle.latest_preview();
            thread::sleep(Duration::from_millis(5));
        }
        let preview = preview.unwrap();
        assert_eq!((preview.width, preview.height), (64, 48));
        assert_eq!(preview.data.len(), 64 * 48 * 3 / 2);
        assert_eq!(handle.snapshot().phase, UiPhase::Streaming);

        // Battery stays on 87 across invalid values and the zoom event.
        while handle.snapshot().last_button != Some((BUTTON_ZOOM, 50)) {
            assert!(
                Instant::now() < deadline,
                "UI snapshot did not receive button events"
            );
            thread::sleep(Duration::from_millis(5));
        }
        let live = handle.snapshot();
        let battery = live.phone_battery.expect("valid battery reading missing");
        assert_eq!(battery.percent(), 87);
        assert!(!battery.is_stale(Instant::now()));
        assert_eq!(live.last_button, Some((BUTTON_ZOOM, 50)));

        handle
            .send(ui::ControlCommand::Button {
                button: 4,
                value: 37,
            })
            .unwrap();
        handle
            .send(ui::ControlCommand::FocusPoint {
                x: 0.25,
                y: 0.75,
                action: FocusAction::TapLock,
            })
            .unwrap();
        handle
            .send(ui::ControlCommand::ChangeFormat {
                width: 32,
                height: 24,
                fps: 24.0,
            })
            .unwrap();

        let summary = runner.join().unwrap().unwrap();
        server.join().unwrap();
        assert!(summary.stats.video_decoded >= 1);
        let final_snapshot = handle.snapshot();
        assert_eq!(final_snapshot.phase, UiPhase::Ended);
        assert!(final_snapshot.summary.is_some());
        assert_eq!(final_snapshot.selected.unwrap().selection.width, 32);
        assert!(final_snapshot.phone_battery.is_none());
        assert_eq!(summary.phone_battery_last, Some(87));
        // Command channel is closed after the session ends.
        assert!(handle
            .send(ui::ControlCommand::Button {
                button: 4,
                value: 0
            })
            .is_err());
    }

    #[test]
    fn loopback_ui_stop_before_handshake() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (accepted_tx, accepted_rx) = std::sync::mpsc::channel();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            accepted_tx.send(()).unwrap();
            s.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut buf = [0u8; 64];
            while Instant::now() < deadline {
                match s.read(&mut buf) {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(e)
                        if matches!(
                            e.kind(),
                            ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                        ) => {}
                    Err(_) => break,
                }
            }
        });

        let state = Arc::new(Mutex::new(MockState::default()));
        let factory: Arc<dyn DecoderFactory> = Arc::new(MockFactory::new(state));
        let (handle, runtime) = ui::new_ui_session(addr.to_string());
        let mut cfg = base_cfg();
        cfg.connect = addr.to_string();
        cfg.seconds = Some(10);
        cfg.read_timeout_ms = 50;
        let runner = thread::spawn(move || run_session_ui_with_factory(&cfg, factory, runtime));

        accepted_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("server did not accept connection");
        // Let the session enter its read wait before the peer's format list
        // has arrived, then request Disconnect from the UI bridge.
        thread::sleep(Duration::from_millis(60));
        handle.send(ui::ControlCommand::Stop).unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        while handle.snapshot().phase != UiPhase::Ended {
            assert!(
                Instant::now() < deadline,
                "session did not stop before handshake"
            );
            thread::sleep(Duration::from_millis(5));
        }
        let summary = runner.join().unwrap().unwrap();
        server.join().unwrap();
        assert_eq!(summary.stop_reason, StopReason::UserStop);
        assert!(summary.selected.is_none());
        assert_eq!(summary.stats.video_rx, 0);
        assert!(handle
            .send(ui::ControlCommand::Button {
                button: 4,
                value: 0
            })
            .is_err());
    }

    #[test]
    fn audio_worker_pushes_decoded_pcm_to_queue() {
        let (tx, rx) = sync_channel::<Vec<u8>>(4);
        let queue = PcmQueue::new(100);
        let stop = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(Stats::default());
        let mock_state = Arc::new(Mutex::new(MockState::default()));
        let decoder: Box<dyn AudioDecoder> = Box::new(MockAudioDecoder {
            state: Arc::clone(&mock_state),
        });
        let worker_queue = queue.clone();
        let worker_stats = Arc::clone(&stats);
        let worker_stop = Arc::clone(&stop);
        let join = thread::spawn(move || {
            audio_worker(
                rx,
                decoder,
                None,
                worker_stats,
                worker_stop,
                Some(worker_queue),
                #[cfg(windows)]
                None,
                None,
                #[cfg(target_os = "macos")]
                None,
            )
        });
        tx.send(vec![0xAB, 0xCD]).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while queue.len() < 2 {
            assert!(
                Instant::now() < deadline,
                "audio worker did not push decoded PCM"
            );
            thread::sleep(Duration::from_millis(5));
        }
        stop.store(true, Ordering::Relaxed);
        drop(tx);
        assert!(join.join().unwrap().is_ok());
        assert_eq!(queue.pop(), Some(1));
        assert_eq!(queue.pop(), Some(-1));
        let snapshot = stats.snapshot();
        assert_eq!(snapshot.audio_processed, 1);
        assert_eq!(snapshot.audio_decoded, 1);
        assert_eq!(snapshot.audio_samples, 2);
        assert_eq!(mock_state.lock().unwrap().audio_decode_calls, 1);
    }

    #[test]
    fn stdin_control_parses_documented_commands() {
        assert!(parse_stdin_command("  ").unwrap().is_none());
        assert!(parse_stdin_command("# comment").unwrap().is_none());
        assert_eq!(
            parse_stdin_command("button 10 0").unwrap(),
            Some(ui::ControlCommand::Button {
                button: 10,
                value: 0
            })
        );
        assert_eq!(
            parse_stdin_command("button 7 -1").unwrap(),
            Some(ui::ControlCommand::Button {
                button: 7,
                value: -1
            })
        );
        assert_eq!(
            parse_stdin_command("focus_point 0.25 0.75 1").unwrap(),
            Some(ui::ControlCommand::FocusPoint {
                x: 0.25,
                y: 0.75,
                action: FocusAction::UnlockContinuous,
            })
        );
        assert_eq!(
            parse_stdin_command("focus_distance 1 2.5").unwrap(),
            Some(ui::ControlCommand::FocusDistance {
                flags: 1,
                distance: 2.5,
            })
        );
        assert_eq!(
            parse_stdin_command("format 1920 1080 30").unwrap(),
            Some(ui::ControlCommand::ChangeFormat {
                width: 1920,
                height: 1080,
                fps: 30.0,
            })
        );
        assert_eq!(
            parse_stdin_command("stop").unwrap(),
            Some(ui::ControlCommand::Stop)
        );
        assert!(parse_stdin_command("button nope 1").is_err());
        assert!(parse_stdin_command("focus_point 1 1 2").is_err());
        assert!(parse_stdin_command("unknown").is_err());
    }

    #[test]
    fn status_json_escapes_strings_and_reports_fields() {
        let mut snapshot = ui::UiSnapshot {
            phase: UiPhase::Streaming,
            endpoint: "192.168.1.8:4699".to_owned(),
            peer_name: Some("Pixel \"9\"\\x".to_owned()),
            peer_uid: Some("00ff".to_owned()),
            phone_battery: PhoneBattery::from_percent(87, Instant::now()),
            phone_mic_echo: Some(true),
            format_audio_available: Some(true),
            ..ui::UiSnapshot::default()
        };
        snapshot.selected = Some(SelectedFormat {
            selection: FormatSelect::new(true, Codec::H264, 1280, 720, 30.0).unwrap(),
        });
        let json = status_json(&snapshot);
        assert!(json.contains("\"phase\":\"streaming\""));
        assert!(json.contains("\"peer\":\"Pixel \\\"9\\\"\\\\x\""));
        assert!(json.contains("\"selected\":\"1280x720@30\""));
        assert!(json.contains("\"codec\":\"h264\""));
        assert!(json.contains("\"battery\":87"));
        assert!(json.contains("\"mic\":true"));
        snapshot.phase = UiPhase::Error;
        snapshot.last_error = Some("boom\nline".to_owned());
        let json = status_json(&snapshot);
        assert!(json.contains("\"phase\":\"error\""));
        assert!(json.contains("\"error\":\"boom\\nline\""));
    }

    fn summary_line<'a>(text: &'a str, prefix: &str) -> &'a str {
        text.lines()
            .find(|line| line.starts_with(prefix))
            .unwrap_or_else(|| panic!("missing summary line starting with {prefix:?}"))
    }

    fn assert_ms3_value(value: &str) {
        let Some((whole, frac)) = value.split_once('.') else {
            panic!("missing decimal point in {value:?}");
        };
        assert!(!whole.is_empty(), "{value:?}");
        assert!(whole.chars().all(|ch| ch.is_ascii_digit()), "{value:?}");
        assert_eq!(frac.len(), 3, "{value:?}");
        assert!(frac.chars().all(|ch| ch.is_ascii_digit()), "{value:?}");
    }

    #[test]
    fn loopback_profile_disabled_keeps_summary_without_latency_lines() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            s.write_all(&encode_device()).unwrap();
            s.write_all(&encode_formats(1, &[(1280, 720, 30.0)]))
                .unwrap();
            let _ = read_handshake(&mut s);
            s.write_all(&encode_video(0.9, annexb_config())).unwrap();
            s.write_all(&encode_video(1.0, h264_unit(0x65, &[0xb8, 0x40])))
                .unwrap();
            let acks = read_acks(&mut s, 1);
            assert_eq!(acks.len(), 1);
        });
        let mut cfg = base_cfg();
        cfg.connect = addr.to_string();
        cfg.seconds = Some(5);
        cfg.read_timeout_ms = 50;
        assert!(!cfg.profile_latency);
        let summary = run_session(&cfg).unwrap();
        server.join().unwrap();

        assert_eq!(summary.stop_reason, StopReason::PeerClosed);
        assert_eq!(summary.stats.video_rx, 2);
        assert_eq!(summary.stats.video_decoded, 1);
        assert!(summary.latency.is_none());
        let text = format_summary(&summary);
        assert!(!text.contains("latency"), "{text}");
        assert_eq!(summary.worker_errors.len(), 0);
    }

    #[test]
    fn loopback_profile_enabled_records_video_stages() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            s.write_all(&encode_device()).unwrap();
            s.write_all(&encode_formats(1, &[(1280, 720, 30.0)]))
                .unwrap();
            let _ = read_handshake(&mut s);
            s.write_all(&encode_video(0.9, annexb_config())).unwrap();
            s.write_all(&encode_video(1.0, h264_unit(0x65, &[0xb8, 0x40])))
                .unwrap();
            s.write_all(&encode_video(1.033, h264_unit(0x41, &[0x9a, 0x11])))
                .unwrap();
            let acks = read_acks(&mut s, 2);
            assert_eq!(acks.len(), 2);
        });
        let state = Arc::new(Mutex::new(MockState::default()));
        let factory: Arc<dyn DecoderFactory> = Arc::new(MockFactory::new(Arc::clone(&state)));
        let mut cfg = base_cfg();
        cfg.connect = addr.to_string();
        cfg.seconds = Some(5);
        cfg.read_timeout_ms = 50;
        cfg.decoder = DecoderKind::Native;
        cfg.profile_latency = true;
        let summary = run_session_with_factory(&cfg, factory).unwrap();
        server.join().unwrap();

        assert_eq!(summary.stats.video_rx, 3);
        assert_eq!(summary.stats.video_decoded, 2);
        let latency = summary.latency.as_ref().expect("latency summary");
        assert_eq!(latency.frames, 2);
        assert_eq!(latency.epochs, 1);
        assert_eq!(latency.untraced_outputs, 0);
        for stage in [
            VideoStage::RxToEnqueue,
            VideoStage::QueueWait,
            VideoStage::WorkerPrep,
            VideoStage::Decode,
            VideoStage::RxToDecode,
        ] {
            let stage_summary = latency
                .stage(stage)
                .unwrap_or_else(|| panic!("missing {stage:?}"));
            assert_eq!(stage_summary.count, 2, "{stage:?}");
            assert!(stage_summary.p95_ns >= stage_summary.p50_ns, "{stage:?}");
            assert!(stage_summary.p99_ns >= stage_summary.p95_ns, "{stage:?}");
        }
        for stage in [
            VideoStage::DecodeToHandoff,
            VideoStage::SinkWait,
            VideoStage::Publish,
            VideoStage::RxToPublish,
        ] {
            assert!(latency.stage(stage).is_none(), "{stage:?} should be absent");
        }
        assert!(latency.startup.connect_to_first_rx_ns.is_some());
        assert!(latency.startup.handshake_to_first_rx_ns.is_some());
        assert!(latency.startup.connect_to_first_decode_ns.is_some());
        assert!(latency.startup.handshake_to_first_decode_ns.is_some());
        assert!(latency.startup.connect_to_first_publish_ns.is_none());
        assert!(latency.startup.handshake_to_first_publish_ns.is_none());

        let text = format_summary(&summary);
        assert!(text.contains("latency: enabled=1 frames=2 epochs=1\n"));
        for key in [
            "rx_to_enqueue",
            "queue_wait",
            "worker_prep",
            "decode",
            "rx_to_decode",
        ] {
            let line = summary_line(&text, &format!("latency_{key}: "));
            assert!(line.contains("n=2 "), "{line}");
            for field in ["p50_ms=", "p95_ms=", "p99_ms=", "mean_ms=", "max_ms="] {
                let start = line
                    .find(field)
                    .unwrap_or_else(|| panic!("missing {field} in {line}"));
                let value = line[start + field.len()..]
                    .split_whitespace()
                    .next()
                    .expect("ms value");
                assert_ms3_value(value);
            }
        }
        let startup = summary_line(&text, "latency_startup: ");
        for field in [
            "connect_to_first_rx_ms=",
            "handshake_to_first_rx_ms=",
            "connect_to_first_decode_ms=",
            "handshake_to_first_decode_ms=",
        ] {
            let start = startup
                .find(field)
                .unwrap_or_else(|| panic!("missing {field} in {startup}"));
            let value = startup[start + field.len()..]
                .split_whitespace()
                .next()
                .expect("startup value");
            assert_ms3_value(value);
        }
        assert!(!text.contains("latency_publish:"));
        assert!(!text.contains("latency_sink_wait:"));
        assert!(!text.contains("connect_to_first_publish_ms"));
    }

    #[cfg(windows)]
    #[test]
    fn loopback_profile_enabled_shm_records_publish_stages() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let shm_name = unique_shm_name("profile");
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            s.write_all(&encode_device()).unwrap();
            s.write_all(&encode_formats(FLAG_AUDIO_AVAILABLE, &[(64, 48, 30.0)]))
                .unwrap();
            let _ = read_handshake(&mut s);
            s.write_all(&encode_video(0.9, annexb_config())).unwrap();
            s.write_all(&encode_video(1.0, h264_unit(0x65, &[0xb8, 0x40])))
                .unwrap();
            s.write_all(&encode_video(1.033, h264_unit(0x41, &[0x9a, 0x11])))
                .unwrap();
            let acks = read_acks(&mut s, 2);
            assert_eq!(acks.len(), 2);
            // Keep the connection open until the host's 1 s deadline so the
            // worker/sink can publish both frames.
            let mut rbuf = [0u8; 256];
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                match s.read(&mut rbuf) {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                    Err(_) => break,
                }
            }
        });
        let state = Arc::new(Mutex::new(MockState {
            frame_width: 64,
            frame_height: 48,
            ..MockState::default()
        }));
        let factory: Arc<dyn DecoderFactory> = Arc::new(MockFactory::new(state));
        let mut cfg = base_cfg();
        cfg.connect = addr.to_string();
        cfg.seconds = Some(1);
        cfg.read_timeout_ms = 50;
        cfg.decoder = DecoderKind::Native;
        cfg.video_sink = VideoSinkMode::Shm;
        cfg.shm_name = shm_name.clone();
        cfg.profile_latency = true;
        let summary = run_session_with_factory(&cfg, factory).unwrap();
        server.join().unwrap();

        assert_eq!(summary.stop_reason, StopReason::SecondsElapsed);
        assert_eq!(summary.video_sink_name.as_deref(), Some(shm_name.as_str()));
        assert_eq!(summary.stats.video_decoded, 2);
        assert_eq!(summary.stats.video_published, 2);
        let latency = summary.latency.as_ref().expect("latency summary");
        assert_eq!(latency.frames, 2);
        let decode = latency.stage(VideoStage::Decode).expect("decode");
        assert_eq!(decode.count, 2);
        let handoff = latency.stage(VideoStage::DecodeToHandoff).expect("handoff");
        let sink_wait = latency.stage(VideoStage::SinkWait).expect("sink_wait");
        let publish = latency.stage(VideoStage::Publish).expect("publish");
        let rx_to_publish = latency
            .stage(VideoStage::RxToPublish)
            .expect("rx_to_publish");
        assert_eq!(publish.count, summary.stats.video_published);
        assert_eq!(sink_wait.count, publish.count);
        assert_eq!(rx_to_publish.count, publish.count);
        assert!(publish.count <= latency.frames);
        assert!(handoff.count >= publish.count);
        assert!(handoff.count <= latency.frames);
        assert!(latency.startup.connect_to_first_publish_ns.is_some());
        assert!(latency.startup.handshake_to_first_publish_ns.is_some());

        let text = format_summary(&summary);
        assert!(text.contains("latency_sink_wait: n="));
        assert!(text.contains("latency_publish: n="));
        assert!(text.contains("latency_rx_to_publish: n="));
        assert!(text.contains("connect_to_first_publish_ms="));
        assert!(text.contains("handshake_to_first_publish_ms="));
    }

    #[test]
    fn video_worker_profile_propagates_trace_through_decode_and_handoff() {
        use crate::queue::PushResult;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = TcpStream::connect(addr).unwrap();
        let (_server_side, _) = listener.accept().unwrap();
        let (tx, tx_join) = spawn_writer(client);
        let tx_keep = tx.clone();

        let queue = Arc::new(VideoQueue::new(1024));
        assert_eq!(
            queue.push(traced_video_chunk(1.0, h264_unit(0x65, &[0xb8, 0x40]), 1)),
            PushResult::Pushed
        );
        assert_eq!(
            queue.push(traced_video_chunk(1.033, h264_unit(0x41, &[0x9a, 0x11]), 2)),
            PushResult::Pushed
        );

        let state = Arc::new(Mutex::new(MockState {
            flush_frames: 1,
            ..MockState::default()
        }));
        let decoder: Box<dyn VideoDecoder> = Box::new(MockVideoDecoder {
            state: Arc::clone(&state),
        });
        let shared_stats = Arc::new(Stats::default());
        let profiler = Arc::new(LatencyProfiler::new(Instant::now()));
        let decoded_sink = Arc::new(DecodedFrameQueue::new(8));
        let worker_queue = Arc::clone(&queue);
        let worker_stats = Arc::clone(&shared_stats);
        let worker_sink = Arc::clone(&decoded_sink);
        let worker_profiler = Some(Arc::clone(&profiler));
        let worker = thread::spawn(move || {
            video_worker(
                worker_queue,
                tx,
                AckMode::Receive,
                Codec::H264,
                decoder,
                None,
                worker_stats,
                Some(worker_sink),
                None,
                worker_profiler,
            )
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if shared_stats.snapshot().video_decoded >= 2 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "worker did not decode expected frames"
            );
            thread::sleep(Duration::from_millis(5));
        }
        queue.close();
        assert!(worker.join().unwrap().is_ok());
        tx_keep.close();
        assert!(tx_join.join().is_ok());

        let snapshot = shared_stats.snapshot();
        assert_eq!(snapshot.video_decoded, 3, "2 normal + 1 flush frame");
        assert_eq!(state.lock().unwrap().decode_calls, vec![1.0, 1.033]);
        assert_eq!(state.lock().unwrap().flush_calls, 1);
        let summary = profiler.finish();
        assert_eq!(summary.frames, 2);
        assert_eq!(summary.epochs, 1);
        for stage in [
            VideoStage::RxToEnqueue,
            VideoStage::QueueWait,
            VideoStage::WorkerPrep,
            VideoStage::Decode,
            VideoStage::DecodeToHandoff,
            VideoStage::RxToDecode,
        ] {
            assert_eq!(
                summary.stage(stage).map_or(0, |stage| stage.count),
                2,
                "{stage:?}"
            );
        }
        for stage in [
            VideoStage::SinkWait,
            VideoStage::Publish,
            VideoStage::RxToPublish,
        ] {
            assert!(summary.stage(stage).is_none(), "{stage:?}");
        }
        let mut delivered = Vec::new();
        for _ in 0..3 {
            delivered.push(
                decoded_sink
                    .pop(Duration::from_millis(10))
                    .expect("delivered frame"),
            );
        }
        decoded_sink.close();
        assert!(decoded_sink.pop(Duration::from_millis(5)).is_none());
        assert_eq!(delivered.iter().filter(|f| f.trace.is_some()).count(), 2);
        assert!(delivered
            .iter()
            .filter_map(|f| f.trace)
            .all(|trace| trace.handoff_at.is_some() && trace.decode_done_at.is_some()));
    }

    #[test]
    fn video_worker_profile_decode_error_records_no_sample_and_still_merges() {
        use crate::queue::PushResult;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = TcpStream::connect(addr).unwrap();
        let (_server_side, _) = listener.accept().unwrap();
        let (tx, tx_join) = spawn_writer(client);
        let tx_keep = tx.clone();

        let queue = Arc::new(VideoQueue::new(1024));
        assert_eq!(
            queue.push(traced_video_chunk(1.0, h264_unit(0x65, &[0xb8, 0x40]), 1)),
            PushResult::Pushed
        );
        assert_eq!(
            queue.push(traced_video_chunk(1.1, h264_unit(0x41, &[0x9a, 0x11]), 2)),
            PushResult::Pushed
        );
        let state = Arc::new(Mutex::new(MockState {
            fail_pts: Some(1.1),
            ..MockState::default()
        }));
        let decoder: Box<dyn VideoDecoder> = Box::new(MockVideoDecoder {
            state: Arc::clone(&state),
        });
        let shared_stats = Arc::new(Stats::default());
        let profiler = Arc::new(LatencyProfiler::new(Instant::now()));
        let worker_queue = Arc::clone(&queue);
        let worker_stats = Arc::clone(&shared_stats);
        let worker_profiler = Some(Arc::clone(&profiler));
        let worker = thread::spawn(move || {
            video_worker(
                worker_queue,
                tx,
                AckMode::Receive,
                Codec::H264,
                decoder,
                None,
                worker_stats,
                None,
                None,
                worker_profiler,
            )
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let snapshot = shared_stats.snapshot();
            let calls = state.lock().unwrap().decode_calls.len();
            if snapshot.video_decoded >= 1 && snapshot.video_decode_errors >= 1 && calls >= 2 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "worker did not finish the failing decode"
            );
            thread::sleep(Duration::from_millis(5));
        }
        queue.close();
        assert!(worker.join().unwrap().is_ok());
        tx_keep.close();
        assert!(tx_join.join().is_ok());

        let snapshot = shared_stats.snapshot();
        assert_eq!(state.lock().unwrap().decode_calls, vec![1.0, 1.1]);
        assert_eq!(snapshot.video_decoded, 1);
        assert_eq!(snapshot.video_decode_errors, 1);
        let summary = profiler.finish();
        assert_eq!(summary.frames, 1, "failed decode adds no sample");
        assert_eq!(summary.epochs, 1);
        assert_eq!(
            summary.stage(VideoStage::Decode).map(|stage| stage.count),
            Some(1)
        );
        assert_eq!(
            summary
                .stage(VideoStage::RxToDecode)
                .map(|stage| stage.count),
            Some(1)
        );
    }

    #[test]
    fn deliver_decoded_frames_records_handoff_only_for_pushed_frames() {
        let stats = Stats::default();
        let sink = Arc::new(DecodedFrameQueue::new(1));
        let now = Instant::now();
        let make_frame = |pts_seconds: f32, id: u64| {
            let mut trace = FrameTrace::new(id, now, now);
            trace.decode_started_at = now;
            trace.decode_done_at = Some(now);
            DecodedVideoFrame {
                pts_seconds,
                received_at: now,
                width: 2,
                height: 2,
                format: PixelFormat::Nv12,
                data: vec![0; 6],
                trace: Some(trace),
            }
        };
        let profiler = Arc::new(LatencyProfiler::new(now));
        let mut latency = LatencyThread::new(Some(Arc::clone(&profiler)));
        deliver_decoded_frames(
            vec![make_frame(1.0, 1), make_frame(2.0, 2)],
            Some(&sink),
            &stats,
            latency.local_mut(),
        );
        latency.merge_now();
        assert_eq!(stats.snapshot().video_dropped_sink, 1);
        let summary = profiler.finish();
        assert_eq!(summary.frames, 0);
        assert_eq!(
            summary
                .stage(VideoStage::DecodeToHandoff)
                .map(|stage| stage.count),
            Some(1)
        );
        let delivered = sink.pop(Duration::from_millis(10)).expect("pushed frame");
        assert_eq!(delivered.pts_seconds, 1.0);
        assert!(delivered.trace.and_then(|trace| trace.handoff_at).is_some());
        sink.close();
    }
}
