//! ADB-based USB discovery and local port forwarding.
//!
//! The watcher enumerates ready devices with `adb devices`, assigns each new
//! device two predictable local forward ports starting at `4600` (4600/4601,
//! 4602/4603, ... skipping ports already in use), and runs:
//!
//! ```text
//! adb -s <serial> forward tcp:<p1> tcp:4697
//! adb -s <serial> forward tcp:<p2> tcp:4699
//! ```
//!
//! It then fetches the 0x118-byte device block from `127.0.0.1:<p1>` with an
//! explicit timeout and merges the peer into the [`PeerTable`] with
//! `127.0.0.1:<p2>` as its ADB session endpoint and the USB flag set.
//!
//! Cleanup on device removal and shutdown removes **only** the forwards this
//! watcher created (`adb -s <serial> forward --remove tcp:<port>`). The module
//! never constructs or executes `adb kill-server`, so it cannot disrupt other
//! ADB clients such as Android Studio or emulators. Arguments are passed
//! directly to [`std::process::Command`] without a shell, so serials and paths
//! cannot inject shell syntax.
//!
//! Missing `adb` is reported gracefully as [`TransportError::AdbUnavailable`];
//! nothing in this module panics when `adb` is absent.

use std::{
    collections::{
        BTreeMap,
        BTreeSet,
    },
    ffi::{
        OsStr,
        OsString,
    },
    io::{
        ErrorKind,
        Read,
    },
    net::{
        Ipv4Addr,
        SocketAddr,
    },
    path::{
        Path,
        PathBuf,
    },
    process::{
        Command,
        Stdio,
    },
    sync::{
        atomic::{
            AtomicBool,
            Ordering,
        },
        mpsc::{
            self,
            RecvTimeoutError,
        },
        Mutex,
        PoisonError,
    },
    thread::JoinHandle,
    time::{
        Duration,
        Instant,
    },
};

use phone_as_webcam_proto::DeviceBlock;

use crate::{
    error::{
        TransportError,
        TransportResult,
    },
    peer::{
        PeerSource,
        PeerTable,
        Uid,
    },
    tcp,
    INFO_PORT,
    SESSION_PORT,
};

/// First local TCP port tried when allocating ADB forward ports.
pub const DEFAULT_FIRST_FORWARD_PORT: u16 = 4600;
/// Default delay between ADB watcher poll cycles.
pub const DEFAULT_ADB_POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Default timeout for a single `adb` process invocation.
pub const DEFAULT_ADB_COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
/// Default timeout for fetching the 0x118 block over the forwarded port.
pub const DEFAULT_ADB_FETCH_TIMEOUT: Duration = Duration::from_secs(2);
/// Largest accepted stdout/stderr payload from an `adb` child process.
const MAX_ADB_OUTPUT_BYTES: usize = 256 * 1024;
/// Polling slice while waiting for an `adb` child process.
const CHILD_POLL_SLICE: Duration = Duration::from_millis(10);
/// Extra bounded grace period for collecting pipe output after child exit.
const OUTPUT_COLLECT_GRACE: Duration = Duration::from_millis(250);
/// Slice used to keep watcher shutdown responsive during the poll delay.
const STOP_SLICE: Duration = Duration::from_millis(50);
/// Minimum effective poll interval for [`AdbWatcher::run`].
const MIN_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Deterministic allocator for pairs of local TCP forward ports.
///
/// Ports are scanned upward from `start` (at least 1), skipping every port in
/// the used set. [`PortAllocator::allocate_pair`] reserves both returned ports
/// atomically; [`PortAllocator::release`] makes a port available again.
#[derive(Debug, Clone)]
pub struct PortAllocator {
    start: u16,
    used: BTreeSet<u16>,
}

impl PortAllocator {
    /// Create an allocator starting the scan at `start.max(1)`.
    #[must_use]
    pub fn new(start: u16) -> Self {
        Self {
            start: start.max(1),
            used: BTreeSet::new(),
        }
    }

    /// Create an allocator pre-populated with already-used ports (port 0 is
    /// ignored).
    #[must_use]
    pub fn with_used(start: u16, used: impl IntoIterator<Item = u16>) -> Self {
        let mut allocator = Self::new(start);
        allocator
            .used
            .extend(used.into_iter().filter(|&port| port != 0));
        allocator
    }

    /// Mark `port` as used, returning whether it was newly reserved. Port 0
    /// cannot be reserved and returns `false`.
    pub fn reserve(&mut self, port: u16) -> bool {
        port != 0 && self.used.insert(port)
    }

    /// Release a previously used port, returning whether it was present.
    pub fn release(&mut self, port: u16) -> bool {
        self.used.remove(&port)
    }

    /// Whether `port` is currently marked as used.
    #[must_use]
    pub fn is_used(&self, port: u16) -> bool {
        self.used.contains(&port)
    }

    /// Allocate the next pair of free ports and reserve both.
    ///
    /// Returns `None` when fewer than two free ports remain at or above the
    /// configured start.
    pub fn allocate_pair(&mut self) -> Option<(u16, u16)> {
        let first = self.find_free(self.start)?;
        let second = self.find_free(first.checked_add(1)?)?;
        self.used.insert(first);
        self.used.insert(second);
        Some((first, second))
    }

    fn find_free(&self, from: u16) -> Option<u16> {
        (from..=u16::MAX).find(|port| *port != 0 && !self.used.contains(port))
    }
}

/// One testable `adb` invocation. Arguments are always separate argv entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdbCommand {
    /// `adb devices`
    Devices,
    /// `adb -s <serial> forward tcp:<local_port> tcp:<remote_port>`
    Forward {
        /// Device serial from `adb devices`.
        serial: String,
        /// Local TCP port on `127.0.0.1`.
        local_port: u16,
        /// Phone-side TCP port (4697 for info, 4699 for sessions).
        remote_port: u16,
    },
    /// `adb -s <serial> forward --remove tcp:<local_port>`
    RemoveForward {
        /// Device serial from `adb devices`.
        serial: String,
        /// Local TCP port previously forwarded by this watcher.
        local_port: u16,
    },
}

impl AdbCommand {
    /// Build a device-list command (`adb devices`).
    #[must_use]
    pub const fn devices() -> Self {
        Self::Devices
    }

    /// Build a forward command for `serial`.
    #[must_use]
    pub fn forward(serial: impl Into<String>, local_port: u16, remote_port: u16) -> Self {
        Self::Forward {
            serial: serial.into(),
            local_port,
            remote_port,
        }
    }

    /// Build a forward-removal command for `serial`.
    #[must_use]
    pub fn remove_forward(serial: impl Into<String>, local_port: u16) -> Self {
        Self::RemoveForward {
            serial: serial.into(),
            local_port,
        }
    }

    /// Exact argv (excluding the `adb` executable path).
    ///
    /// The serial is always a single argument following `-s`, so spaces or
    /// shell metacharacters in it are never interpreted by a shell.
    #[must_use]
    pub fn args(&self) -> Vec<String> {
        match self {
            Self::Devices => vec!["devices".to_string()],
            Self::Forward {
                serial,
                local_port,
                remote_port,
            } => vec![
                "-s".to_string(),
                serial.clone(),
                "forward".to_string(),
                format!("tcp:{local_port}"),
                format!("tcp:{remote_port}"),
            ],
            Self::RemoveForward { serial, local_port } => vec![
                "-s".to_string(),
                serial.clone(),
                "forward".to_string(),
                "--remove".to_string(),
                format!("tcp:{local_port}"),
            ],
        }
    }

    /// Build a [`Command`] for `adb_path` with these exact arguments (never
    /// through a shell).
    #[must_use]
    pub fn to_command(&self, adb_path: &Path) -> Command {
        let mut command = Command::new(adb_path);
        command.args(self.args());
        command
    }
}

/// State reported for one line of `adb devices` output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdbDeviceState {
    /// Ready for use (`device`).
    Device,
    /// Device is offline.
    Offline,
    /// Host is not authorized to access the device.
    Unauthorized,
    /// Device is in bootloader mode.
    Bootloader,
    /// Device is in recovery mode.
    Recovery,
    /// Device is visible but current user lacks permissions.
    NoPermissions,
    /// Device is authorizing with the host.
    Authorizing,
    /// Any other state text reported by `adb`.
    Other(String),
}

/// One parsed entry from `adb devices`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdbDevice {
    /// Device serial (for example `SYNTHETIC-0001` or `emulator-5554`).
    pub serial: String,
    /// Device state.
    pub state: AdbDeviceState,
}

impl AdbDevice {
    /// Whether the device state is exactly `device` and therefore usable for
    /// forwarding.
    #[must_use]
    pub const fn is_ready(&self) -> bool {
        matches!(self.state, AdbDeviceState::Device)
    }
}

fn dedup_ready_serials(output: &str) -> Vec<String> {
    let mut ready = Vec::new();
    let mut seen = BTreeSet::new();
    for serial in ready_adb_serials(output) {
        if seen.insert(serial.clone()) {
            ready.push(serial);
        }
    }
    ready
}

fn split_serial_and_state(line: &str) -> Option<(&str, &str)> {
    let mut parts = line.splitn(2, char::is_whitespace);
    let serial = parts.next()?;
    let state = parts.next()?.trim();
    if serial.is_empty() || state.is_empty() {
        return None;
    }
    Some((serial, state))
}

/// Parse `adb devices` output into device entries.
///
/// Handles `\r\n` line endings, daemon startup lines (`* daemon ...`), the
/// `List of devices attached` header, error lines (`adb: not found`,
/// `No such file or directory`, `error: ...`), and multi-word states such as
/// `no permissions (...)` (classified as [`AdbDeviceState::NoPermissions`]).
#[must_use]
pub fn parse_adb_devices(output: &str) -> Vec<AdbDevice> {
    let mut devices = Vec::new();
    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('*') {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("list of devices")
            || lower.starts_with("adb:")
            || lower.starts_with("error:")
            || lower.starts_with("warning:")
            || lower.contains("not found")
            || lower.contains("no such file")
        {
            continue;
        }
        let Some((serial, state_text)) = split_serial_and_state(line) else {
            continue;
        };
        let state = match state_text.to_ascii_lowercase().as_str() {
            "device" => AdbDeviceState::Device,
            "offline" => AdbDeviceState::Offline,
            "unauthorized" => AdbDeviceState::Unauthorized,
            "bootloader" => AdbDeviceState::Bootloader,
            "recovery" => AdbDeviceState::Recovery,
            "authorizing" => AdbDeviceState::Authorizing,
            other if other.starts_with("no permissions") => AdbDeviceState::NoPermissions,
            _ => AdbDeviceState::Other(state_text.to_string()),
        };
        devices.push(AdbDevice {
            serial: serial.to_string(),
            state,
        });
    }
    devices
}

/// Return only the serials whose state is `device`, preserving output order.
#[must_use]
pub fn ready_adb_serials(output: &str) -> Vec<String> {
    parse_adb_devices(output)
        .into_iter()
        .filter(AdbDevice::is_ready)
        .map(|device| device.serial)
        .collect()
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        metadata.is_file()
    }
}

/// Locate the `adb` executable.
///
/// - `Some(path)` containing a path separator (or an absolute path) is used
///   directly when it names an existing executable file; otherwise
///   [`TransportError::AdbUnavailable`] is returned without falling back to
///   `PATH`.
/// - A bare `Some(name)` (no path separator) is searched only on `PATH`; it is
///   never resolved against the current working directory implicitly.
/// - `None` searches `PATH` for `adb` (and `adb.exe` on Windows).
///
/// On Unix a candidate must have at least one execute permission bit set.
///
/// # Errors
///
/// Returns [`TransportError::AdbUnavailable`] when no executable is found or
/// the configured path is empty/invalid.
pub fn locate_adb(explicit_path: Option<&Path>) -> TransportResult<PathBuf> {
    let path_var = std::env::var_os("PATH");
    match explicit_path {
        Some(path) => {
            if path.as_os_str().is_empty() {
                return Err(TransportError::AdbUnavailable(
                    "configured adb path is empty".to_string(),
                ));
            }
            if path.components().count() > 1 || path.is_absolute() {
                if is_executable_file(path) {
                    return Ok(path.to_path_buf());
                }
                return Err(TransportError::AdbUnavailable(format!(
                    "adb executable not found at {}",
                    path.display()
                )));
            }
            find_in_path(path.as_os_str(), path_var.as_deref()).ok_or_else(|| {
                TransportError::AdbUnavailable(format!(
                    "adb executable '{}' not found in PATH",
                    path.display()
                ))
            })
        }
        None => {
            // On macOS prefer a bundled adb next to the host binary (app
            // bundle `Contents/MacOS/adb`) or the standard app location
            // before falling back to PATH.
            #[cfg(target_os = "macos")]
            if let Some(found) = find_bundled_adb() {
                return Ok(found);
            }
            find_in_path(OsStr::new("adb"), path_var.as_deref()).ok_or_else(|| {
                TransportError::AdbUnavailable("adb executable not found in PATH".to_string())
            })
        }
    }
}

#[cfg(target_os = "macos")]
fn find_bundled_adb() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("adb"));
            // Contents/MacOS -> Contents/Resources/adb
            if let Some(contents) = dir.parent() {
                candidates.push(contents.join("Resources").join("adb"));
            }
        }
    }
    candidates.push(PathBuf::from(
        "/Applications/phone-as-webcam.app/Contents/MacOS/adb",
    ));
    candidates
        .into_iter()
        .find(|candidate| is_executable_file(candidate))
}

fn find_in_path(program: &OsStr, path_var: Option<&OsStr>) -> Option<PathBuf> {
    if program.is_empty() {
        return None;
    }
    let path_var = path_var?;
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut names: Vec<OsString> = vec![program.to_os_string()];
    #[cfg(windows)]
    if Path::new(program).extension().is_none() {
        let mut with_exe = program.to_os_string();
        with_exe.push(".exe");
        names.push(with_exe);
    }
    for dir in std::env::split_paths(path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        // Windows PATH entries are sometimes quoted.
        let dir_text = dir.as_os_str().to_string_lossy();
        let dir = if let Some(inner) = dir_text
            .strip_prefix('"')
            .and_then(|text| text.strip_suffix('"'))
        {
            PathBuf::from(inner)
        } else {
            dir
        };
        for name in &names {
            let candidate = dir.join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// Testable abstraction over `adb` process invocations.
pub trait AdbRunner: Send + Sync {
    /// Execute one command and return its bounded standard output.
    ///
    /// # Errors
    ///
    /// Implementations return [`TransportError::AdbUnavailable`] when the
    /// program cannot be started, [`TransportError::Timeout`] when the command
    /// exceeds its timeout, or other transport/process errors on failure.
    fn run(&self, command: &AdbCommand) -> TransportResult<String>;
}

/// Runs the real `adb` executable with a bounded timeout and bounded output.
#[derive(Debug, Clone)]
pub struct SystemAdbRunner {
    adb_path: PathBuf,
    timeout: Duration,
}

impl SystemAdbRunner {
    /// Create a runner for `adb_path` with a per-command timeout.
    #[must_use]
    pub fn new(adb_path: impl Into<PathBuf>, timeout: Duration) -> Self {
        Self {
            adb_path: adb_path.into(),
            timeout,
        }
    }
}

impl AdbRunner for SystemAdbRunner {
    fn run(&self, command: &AdbCommand) -> TransportResult<String> {
        run_adb_command(&self.adb_path, command, self.timeout)
    }
}

fn read_bounded_pipe<R: Read>(pipe: Option<R>, limit: usize) -> TransportResult<Vec<u8>> {
    let Some(reader) = pipe else {
        return Ok(Vec::new());
    };
    let max_read = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
    let mut limited = reader.take(max_read);
    let mut bytes = Vec::new();
    limited.read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(TransportError::OutputTooLarge { limit });
    }
    Ok(bytes)
}

fn spawn_pipe_reader<R: Read + Send + 'static>(
    pipe: Option<R>,
    limit: usize,
) -> std::io::Result<mpsc::Receiver<TransportResult<Vec<u8>>>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("phone-webcam-adb-pipe".to_string())
        .spawn(move || {
            let _ = sender.send(read_bounded_pipe(pipe, limit));
        })?;
    Ok(receiver)
}

fn recv_pipe_result(
    receiver: &mpsc::Receiver<TransportResult<Vec<u8>>>,
    deadline: Instant,
) -> TransportResult<Vec<u8>> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    match receiver.recv_timeout(remaining) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout) => Err(TransportError::Timeout {
            operation: "read adb output",
        }),
        Err(RecvTimeoutError::Disconnected) => Err(TransportError::Io(std::io::Error::new(
            ErrorKind::BrokenPipe,
            "adb output reader stopped unexpectedly",
        ))),
    }
}

/// Run `adb_path` with `command`'s exact arguments, no shell, no stdin, and a
/// hard timeout.
///
/// The child is polled with `try_wait`; on timeout it is killed and reaped and
/// [`TransportError::Timeout`] is returned. Standard output and standard error
/// are drained concurrently by reader threads, bounded to 256 KiB each, so a
/// chatty child cannot block on a full pipe, and collection after exit is also
/// bounded by a deadline so an inherited pipe handle cannot hang the caller.
///
/// # Errors
///
/// Returns [`TransportError::InvalidConfig`] for a zero/oversized timeout,
/// [`TransportError::AdbUnavailable`] when the executable cannot be started,
/// [`TransportError::Timeout`] when the command does not exit or its output
/// cannot be collected in time, [`TransportError::OutputTooLarge`] when
/// stdout/stderr exceeds the bound, or [`TransportError::AdbCommandFailed`] on
/// a non-zero exit status.
pub fn run_adb_command(
    adb_path: &Path,
    command: &AdbCommand,
    timeout: Duration,
) -> TransportResult<String> {
    if timeout.is_zero() {
        return Err(TransportError::InvalidConfig(
            "adb command timeout must be greater than zero".to_string(),
        ));
    }
    let deadline = Instant::now().checked_add(timeout).ok_or_else(|| {
        TransportError::InvalidConfig("adb command timeout is too large".to_string())
    })?;
    let args = command.args();
    let mut cmd = Command::new(adb_path);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|err| {
        if err.kind() == ErrorKind::NotFound {
            TransportError::AdbUnavailable(format!("failed to start {}: {err}", adb_path.display()))
        } else {
            TransportError::Io(err)
        }
    })?;
    let stdout_rx = match spawn_pipe_reader(child.stdout.take(), MAX_ADB_OUTPUT_BYTES) {
        Ok(receiver) => receiver,
        Err(err) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(TransportError::Io(err));
        }
    };
    let stderr_rx = match spawn_pipe_reader(child.stderr.take(), MAX_ADB_OUTPUT_BYTES) {
        Ok(receiver) => receiver,
        Err(err) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(TransportError::Io(err));
        }
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(TransportError::Timeout {
                        operation: "adb command",
                    });
                }
                std::thread::sleep(CHILD_POLL_SLICE);
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(TransportError::Io(err));
            }
        }
    };
    // Give already-exited pipe readers a short bounded grace period even if
    // the process consumed the whole command timeout.
    let output_deadline = Instant::now()
        .checked_add(OUTPUT_COLLECT_GRACE)
        .map_or(deadline, |grace| deadline.max(grace));
    let stdout_result = recv_pipe_result(&stdout_rx, output_deadline);
    let stderr_result = recv_pipe_result(&stderr_rx, output_deadline);
    let stdout = stdout_result?;
    let stderr = stderr_result?;
    if !status.success() {
        return Err(TransportError::AdbCommandFailed {
            args,
            status: status.code(),
            stderr: String::from_utf8_lossy(&stderr).trim().to_string(),
        });
    }
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

/// Testable abstraction for fetching the 0x118 device block over the local
/// info forward.
pub trait DeviceInfoFetcher: Send + Sync {
    /// Fetch and validate the device block from `addr` within `timeout`.
    ///
    /// # Errors
    ///
    /// Returns transport errors from connecting, reading, timing out, or
    /// validating the block.
    fn fetch(&self, addr: SocketAddr, timeout: Duration) -> TransportResult<DeviceBlock>;
}

/// Default [`DeviceInfoFetcher`] using [`tcp::fetch_device_block`].
#[derive(Debug, Clone, Copy, Default)]
pub struct TcpDeviceInfoFetcher;

impl DeviceInfoFetcher for TcpDeviceInfoFetcher {
    fn fetch(&self, addr: SocketAddr, timeout: Duration) -> TransportResult<DeviceBlock> {
        tcp::fetch_device_block(addr, timeout)
    }
}

/// Configuration for [`AdbWatcher`].
#[derive(Debug, Clone)]
pub struct AdbConfig {
    /// Explicit `adb` path (or bare executable name) from `--adb-path`;
    /// `None` searches `PATH`.
    pub adb_path: Option<PathBuf>,
    /// First local port considered by the pair allocator (default 4600).
    pub first_port: u16,
    /// Delay between poll cycles in [`AdbWatcher::run`] (default 2 seconds).
    pub poll_interval: Duration,
    /// Timeout for each `adb` process invocation (default 5 seconds).
    pub command_timeout: Duration,
    /// Timeout for connecting to and reading from the forwarded info port.
    pub fetch_timeout: Duration,
}

impl Default for AdbConfig {
    fn default() -> Self {
        Self {
            adb_path: None,
            first_port: DEFAULT_FIRST_FORWARD_PORT,
            poll_interval: DEFAULT_ADB_POLL_INTERVAL,
            command_timeout: DEFAULT_ADB_COMMAND_TIMEOUT,
            fetch_timeout: DEFAULT_ADB_FETCH_TIMEOUT,
        }
    }
}

/// A device currently tracked by [`AdbWatcher`] with its two forwarded ports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedAdbDevice {
    /// Device serial.
    pub serial: String,
    /// Local port forwarded to phone TCP 4697 (device info).
    pub info_port: u16,
    /// Local port forwarded to phone TCP 4699 (session).
    pub session_port: u16,
    /// Device UID learned from the 0x118 block, once fetched.
    pub uid: Option<Uid>,
}

impl TrackedAdbDevice {
    /// Local info endpoint `127.0.0.1:<info_port>`.
    #[must_use]
    pub fn info_addr(&self) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, self.info_port))
    }

    /// Local session endpoint `127.0.0.1:<session_port>`.
    #[must_use]
    pub fn session_addr(&self) -> SocketAddr {
        SocketAddr::from((Ipv4Addr::LOCALHOST, self.session_port))
    }
}

/// Summary of one watcher poll or shutdown pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AdbPollReport {
    /// Ready serials reported by `adb devices` during this poll.
    pub ready_serials: Vec<String>,
    /// Forwards newly created during this poll.
    pub added: Vec<TrackedAdbDevice>,
    /// Tracked devices removed (and whose own forwards were removed) in this
    /// pass.
    pub removed: Vec<TrackedAdbDevice>,
    /// Peers merged from newly fetched device blocks during this poll.
    pub peers_merged: Vec<Uid>,
    /// Non-fatal errors encountered during the pass.
    pub errors: Vec<String>,
}

/// How long local ports from a failed `adb forward` stay quarantined before
/// the allocator may hand them out again.
const FORWARD_FAILURE_COOLDOWN: Duration = Duration::from_secs(30);

/// Peer-table mutation produced by a watcher pass and applied while holding
/// the peer-table lock.
#[derive(Debug)]
enum AdbPeerOp {
    Merge {
        uid: Uid,
        category: u16,
        name: String,
        local_port: u16,
    },
    Refresh {
        uid: Uid,
        category: u16,
        name: String,
        local_port: u16,
    },
    RemoveIfOwner {
        uid: Uid,
        local_port: u16,
        fallback_port: Option<u16>,
    },
    RemoveByPort {
        local_port: u16,
    },
}

impl AdbPeerOp {
    fn apply(self, peers: &mut PeerTable, now: Instant) {
        match self {
            Self::Merge {
                uid,
                category,
                name,
                local_port,
            } => {
                peers.merge_adb(uid, category, Some(&name), local_port, now);
            }
            Self::Refresh {
                uid,
                category,
                name,
                local_port,
            } => {
                if let Some(peer) = peers.get_mut(&uid) {
                    peer.last_seen = Some(now);
                } else {
                    peers.merge_adb(uid, category, Some(&name), local_port, now);
                }
            }
            Self::RemoveIfOwner {
                uid,
                local_port,
                fallback_port,
            } => {
                let owns = peers
                    .get(&uid)
                    .is_some_and(|peer| peer.adb_port == Some(local_port));
                if !owns {
                    return;
                }
                if let Some(fallback) = fallback_port {
                    if let Some(peer) = peers.get_mut(&uid) {
                        peer.adb_port = Some(fallback);
                        peer.usb = true;
                        peer.source.insert(PeerSource::ADB);
                        peer.last_seen = Some(now);
                    }
                } else {
                    peers.remove_adb(&uid);
                }
            }
            Self::RemoveByPort { local_port } => {
                let uid = peers
                    .iter()
                    .find(|peer| peer.adb_port == Some(local_port))
                    .map(|peer| peer.uid);
                if let Some(uid) = uid {
                    peers.remove_adb(&uid);
                }
            }
        }
    }
}

/// ADB device watcher with testable command/fetch injection.
pub struct AdbWatcher {
    config: AdbConfig,
    runner: Box<dyn AdbRunner>,
    fetcher: Box<dyn DeviceInfoFetcher>,
    allocator: PortAllocator,
    tracked: BTreeMap<String, TrackedAdbDevice>,
    /// Last successfully fetched device block per serial, used to re-merge a
    /// peer if it was pruned from the table while the device is still attached.
    blocks: BTreeMap<String, DeviceBlock>,
    /// Ports whose forward failed recently; they stay reserved in the
    /// allocator until this instant so retries advance to fresh ports.
    quarantined: BTreeMap<u16, Instant>,
}

impl std::fmt::Debug for AdbWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdbWatcher")
            .field("config", &self.config)
            .field("tracked", &self.tracked)
            .finish_non_exhaustive()
    }
}

impl AdbWatcher {
    /// Locate `adb` from `config.adb_path` or `PATH` and build a watcher using
    /// the real process runner and TCP device-info fetcher.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::AdbUnavailable`] when `adb` cannot be found;
    /// callers should treat that as "USB discovery disabled" rather than an
    /// error that stops Wi-Fi discovery.
    pub fn new(config: AdbConfig) -> TransportResult<Self> {
        let path = locate_adb(config.adb_path.as_deref())?;
        let runner = SystemAdbRunner::new(path, config.command_timeout);
        Ok(Self::with_runner(config, Box::new(runner)))
    }

    /// Build a watcher with an injected command runner and the default TCP
    /// device-info fetcher.
    #[must_use]
    pub fn with_runner(config: AdbConfig, runner: Box<dyn AdbRunner>) -> Self {
        Self::with_parts(config, runner, Box::new(TcpDeviceInfoFetcher))
    }

    /// Build a watcher with injected command runner and device-info fetcher.
    #[must_use]
    pub fn with_parts(
        config: AdbConfig,
        runner: Box<dyn AdbRunner>,
        fetcher: Box<dyn DeviceInfoFetcher>,
    ) -> Self {
        let allocator = PortAllocator::new(config.first_port);
        Self {
            config,
            runner,
            fetcher,
            allocator,
            tracked: BTreeMap::new(),
            blocks: BTreeMap::new(),
            quarantined: BTreeMap::new(),
        }
    }

    /// Currently tracked devices in serial order.
    pub fn tracked(&self) -> impl Iterator<Item = &TrackedAdbDevice> {
        self.tracked.values()
    }

    /// Run one poll cycle against `peers`.
    ///
    /// Ready devices without a tracked entry get a fresh port pair, both
    /// forwards, and a device-info fetch. Tracked devices that disappear from
    /// `adb devices` (or become offline/unauthorized) have only their own
    /// forwards removed, their ports released, and their ADB endpoint cleared.
    /// Tracked devices that remain ready keep their peer's `last_seen` fresh
    /// (and are re-merged from the cached device block if their peer was
    /// pruned). If `adb devices` itself fails, existing tracking is left
    /// untouched and the error is reported.
    pub fn poll(&mut self, peers: &mut PeerTable, now: Instant) -> AdbPollReport {
        let (report, ops) = self.poll_collect(now);
        for op in ops {
            op.apply(peers, now);
        }
        report
    }

    fn poll_collect(&mut self, now: Instant) -> (AdbPollReport, Vec<AdbPeerOp>) {
        let mut report = AdbPollReport::default();
        let mut ops = Vec::new();
        self.expire_quarantine(now);
        let devices_output = match self.runner.run(&AdbCommand::Devices) {
            Ok(output) => output,
            Err(err) => {
                report.errors.push(format!("adb devices failed: {err}"));
                return (report, ops);
            }
        };
        let ready = dedup_ready_serials(&devices_output);
        report.ready_serials.clone_from(&ready);
        self.remove_missing(&ready, &mut report, &mut ops);
        for serial in &ready {
            if !self.tracked.contains_key(serial) {
                self.try_add_device(serial, now, &mut report);
            }
        }
        self.fetch_pending(&mut report, &mut ops);
        self.refresh_tracked(&mut ops);
        (report, ops)
    }

    fn expire_quarantine(&mut self, now: Instant) {
        let expired: Vec<u16> = self
            .quarantined
            .iter()
            .filter(|(_, until)| now >= **until)
            .map(|(port, _)| *port)
            .collect();
        for port in expired {
            self.quarantined.remove(&port);
            self.allocator.release(port);
        }
    }

    fn quarantine_ports(&mut self, ports: [u16; 2], now: Instant) {
        let until = now.checked_add(FORWARD_FAILURE_COOLDOWN).unwrap_or(now);
        for port in ports {
            // The port stays reserved in the allocator while quarantined; it
            // is released by `expire_quarantine` or `shutdown`.
            self.quarantined.insert(port, until);
        }
    }

    fn remove_missing(
        &mut self,
        ready: &[String],
        report: &mut AdbPollReport,
        ops: &mut Vec<AdbPeerOp>,
    ) {
        let ready_set: BTreeSet<&str> = ready.iter().map(String::as_str).collect();
        let gone: Vec<String> = self
            .tracked
            .keys()
            .filter(|serial| !ready_set.contains(serial.as_str()))
            .cloned()
            .collect();
        // Remove all vanished devices from the tracked map before cleaning any
        // of them up, so a shared-UID fallback never points at another device
        // that is disappearing in the same pass.
        let gone_devices: Vec<TrackedAdbDevice> = gone
            .into_iter()
            .filter_map(|serial| self.tracked.remove(&serial))
            .collect();
        for device in gone_devices {
            self.cleanup_device(device, report, ops);
        }
    }

    fn try_add_device(&mut self, serial: &str, now: Instant, report: &mut AdbPollReport) {
        let Some((info_port, session_port)) = self.allocator.allocate_pair() else {
            report.errors.push(format!(
                "no free local forward ports for adb device {serial}"
            ));
            return;
        };
        let info_forward = AdbCommand::forward(serial.to_string(), info_port, INFO_PORT);
        if let Err(err) = self.runner.run(&info_forward) {
            report.errors.push(format!(
                "adb forward tcp:{info_port} -> {INFO_PORT} failed for {serial}: {err}"
            ));
            self.quarantine_ports([info_port, session_port], now);
            return;
        }
        let session_forward = AdbCommand::forward(serial.to_string(), session_port, SESSION_PORT);
        if let Err(err) = self.runner.run(&session_forward) {
            report.errors.push(format!(
                "adb forward tcp:{session_port} -> {SESSION_PORT} failed for {serial}: {err}"
            ));
            let cleanup = AdbCommand::remove_forward(serial.to_string(), info_port);
            if let Err(cleanup_err) = self.runner.run(&cleanup) {
                report.errors.push(format!(
                    "adb forward --remove tcp:{info_port} failed for {serial}: {cleanup_err}"
                ));
            }
            self.quarantine_ports([info_port, session_port], now);
            return;
        }
        let device = TrackedAdbDevice {
            serial: serial.to_string(),
            info_port,
            session_port,
            uid: None,
        };
        self.tracked.insert(serial.to_string(), device.clone());
        report.added.push(device);
    }

    fn fetch_pending(&mut self, report: &mut AdbPollReport, ops: &mut Vec<AdbPeerOp>) {
        let pending: Vec<String> = self
            .tracked
            .iter()
            .filter(|(_, device)| device.uid.is_none())
            .map(|(serial, _)| serial.clone())
            .collect();
        for serial in pending {
            let Some(device) = self.tracked.get(&serial).cloned() else {
                continue;
            };
            match self
                .fetcher
                .fetch(device.info_addr(), self.config.fetch_timeout)
            {
                Ok(block) => {
                    let uid = Uid::new(block.uid);
                    ops.push(AdbPeerOp::Merge {
                        uid,
                        category: block.category,
                        name: block.name.clone(),
                        local_port: device.session_port,
                    });
                    self.blocks.insert(serial.clone(), block);
                    if let Some(entry) = self.tracked.get_mut(&serial) {
                        entry.uid = Some(uid);
                    }
                    report.peers_merged.push(uid);
                }
                Err(err) => {
                    report.errors.push(format!(
                        "fetch device block for {serial} via tcp:{} failed: {err}",
                        device.info_port
                    ));
                }
            }
        }
    }

    fn refresh_tracked(&mut self, ops: &mut Vec<AdbPeerOp>) {
        for device in self.tracked.values() {
            let Some(uid) = device.uid else {
                continue;
            };
            let Some(block) = self.blocks.get(&device.serial) else {
                continue;
            };
            ops.push(AdbPeerOp::Refresh {
                uid,
                category: block.category,
                name: block.name.clone(),
                local_port: device.session_port,
            });
        }
    }

    fn cleanup_device(
        &mut self,
        device: TrackedAdbDevice,
        report: &mut AdbPollReport,
        ops: &mut Vec<AdbPeerOp>,
    ) {
        for port in [device.info_port, device.session_port] {
            let command = AdbCommand::remove_forward(device.serial.clone(), port);
            if let Err(err) = self.runner.run(&command) {
                report.errors.push(format!(
                    "adb forward --remove tcp:{port} failed for {}: {err}",
                    device.serial
                ));
            }
        }
        self.blocks.remove(&device.serial);
        match device.uid {
            Some(uid) => {
                // If another tracked device still represents the same UID, only
                // release this device's ownership and fall back to the other
                // device's session port instead of clearing ADB entirely.
                let fallback_port = self
                    .tracked
                    .values()
                    .find(|other| {
                        other.uid == Some(uid) && other.session_port != device.session_port
                    })
                    .map(|other| other.session_port);
                ops.push(AdbPeerOp::RemoveIfOwner {
                    uid,
                    local_port: device.session_port,
                    fallback_port,
                });
            }
            None => ops.push(AdbPeerOp::RemoveByPort {
                local_port: device.session_port,
            }),
        }
        self.allocator.release(device.info_port);
        self.allocator.release(device.session_port);
        report.removed.push(device);
    }

    fn shutdown_collect(&mut self) -> (AdbPollReport, Vec<AdbPeerOp>) {
        let mut report = AdbPollReport::default();
        let mut ops = Vec::new();
        let devices: Vec<TrackedAdbDevice> =
            std::mem::take(&mut self.tracked).into_values().collect();
        for device in devices {
            self.cleanup_device(device, &mut report, &mut ops);
        }
        for port in std::mem::take(&mut self.quarantined).into_keys() {
            self.allocator.release(port);
        }
        (report, ops)
    }

    /// Remove every tracked device's own forwards, release its ports, and
    /// clear its ADB peer endpoint. Idempotent; never calls `kill-server`.
    pub fn shutdown(&mut self, peers: &mut PeerTable) -> AdbPollReport {
        let (report, ops) = self.shutdown_collect();
        let now = Instant::now();
        for op in ops {
            op.apply(peers, now);
        }
        report
    }

    /// Run the watcher loop until `stop` becomes `true`, then clean up.
    ///
    /// Every iteration performs `adb` commands and TCP device-info fetches
    /// without holding the `peers` mutex; the mutex is locked only briefly to
    /// apply the resulting peer updates (and during final shutdown cleanup).
    /// The sleep between polls is sliced so a stop request is noticed within
    /// about 50 ms. Returns the shutdown cleanup report.
    pub fn run(&mut self, peers: &Mutex<PeerTable>, stop: &AtomicBool) -> AdbPollReport {
        let interval = self.config.poll_interval.max(MIN_POLL_INTERVAL);
        loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            let (_, ops) = self.poll_collect(Instant::now());
            if !ops.is_empty() {
                let apply_now = Instant::now();
                let mut guard = peers.lock().unwrap_or_else(PoisonError::into_inner);
                for op in ops {
                    op.apply(&mut guard, apply_now);
                }
            }
            let mut remaining = interval;
            while !remaining.is_zero() && !stop.load(Ordering::Relaxed) {
                let slice = remaining.min(STOP_SLICE);
                std::thread::sleep(slice);
                remaining = remaining.saturating_sub(slice);
            }
        }
        let (report, ops) = self.shutdown_collect();
        if !ops.is_empty() {
            let mut guard = peers.lock().unwrap_or_else(PoisonError::into_inner);
            let now = Instant::now();
            for op in ops {
                op.apply(&mut guard, now);
            }
        }
        report
    }

    /// Spawn [`AdbWatcher::run`] on a named background thread.
    ///
    /// # Errors
    ///
    /// Returns [`TransportError::Io`] if the operating system refuses to spawn
    /// the thread.
    pub fn spawn(
        mut self,
        peers: std::sync::Arc<Mutex<PeerTable>>,
        stop: std::sync::Arc<AtomicBool>,
    ) -> TransportResult<JoinHandle<AdbPollReport>> {
        std::thread::Builder::new()
            .name("phone-webcam-adb".to_string())
            .spawn(move || self.run(&peers, &stop))
            .map_err(TransportError::Io)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::too_many_lines)]

    use std::{
        ffi::OsStr,
        net::{
            Ipv4Addr,
            SocketAddr,
            SocketAddrV4,
        },
        path::{
            Path,
            PathBuf,
        },
        sync::{
            Arc,
            Mutex,
        },
        time::{
            Duration,
            Instant,
            SystemTime,
            UNIX_EPOCH,
        },
    };

    use phone_as_webcam_proto::DeviceBlock;

    use super::{
        find_in_path,
        locate_adb,
        parse_adb_devices,
        read_bounded_pipe,
        ready_adb_serials,
        run_adb_command,
        AdbCommand,
        AdbConfig,
        AdbDevice,
        AdbDeviceState,
        AdbPollReport,
        AdbRunner,
        AdbWatcher,
        DeviceInfoFetcher,
        PortAllocator,
        TrackedAdbDevice,
    };
    use crate::{
        error::{
            TransportError,
            TransportResult,
        },
        peer::{
            PeerSource,
            PeerTable,
            SessionTarget,
            Uid,
        },
    };

    struct TempDirGuard(PathBuf);

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn port_allocator_assigns_predictable_pairs_and_skips_used_ports() {
        let mut allocator = PortAllocator::new(4600);
        assert_eq!(allocator.allocate_pair(), Some((4600, 4601)));
        assert_eq!(allocator.allocate_pair(), Some((4602, 4603)));
        assert!(allocator.is_used(4600));
        assert!(allocator.is_used(4603));
        assert!(!allocator.is_used(4604));

        assert!(allocator.release(4600));
        assert!(!allocator.release(4600));
        assert_eq!(allocator.allocate_pair(), Some((4600, 4604)));
        assert_eq!(allocator.allocate_pair(), Some((4605, 4606)));

        let mut with_used = PortAllocator::with_used(4600, [4600, 4602, 4604, 0]);
        assert!(with_used.reserve(4605));
        assert!(!with_used.reserve(4605));
        assert!(!with_used.reserve(0));
        // Free ports from 4600: 4601, 4603 (4604/4605 used).
        assert_eq!(with_used.allocate_pair(), Some((4601, 4603)));
        assert_eq!(with_used.allocate_pair(), Some((4606, 4607)));
    }

    #[test]
    fn port_allocator_handles_start_and_upper_bound() {
        let mut zero_start = PortAllocator::new(0);
        assert_eq!(zero_start.allocate_pair(), Some((1, 2)));

        let mut top = PortAllocator::new(u16::MAX - 1);
        assert_eq!(top.allocate_pair(), Some((u16::MAX - 1, u16::MAX)));
        assert_eq!(top.allocate_pair(), None);

        let mut only_one = PortAllocator::with_used(4600, 4601..=u16::MAX);
        assert_eq!(only_one.allocate_pair(), None);

        let mut near_top = PortAllocator::with_used(u16::MAX - 2, [u16::MAX - 1]);
        assert_eq!(near_top.allocate_pair(), Some((u16::MAX - 2, u16::MAX)));
        assert_eq!(near_top.allocate_pair(), None);
    }

    #[test]
    fn adb_command_arguments_are_exact_and_never_include_kill_server() {
        assert_eq!(AdbCommand::Devices.args(), vec!["devices"]);
        assert_eq!(AdbCommand::devices(), AdbCommand::Devices);

        let info = AdbCommand::forward("SERIAL123", 4600, 4697);
        assert_eq!(
            info.args(),
            vec!["-s", "SERIAL123", "forward", "tcp:4600", "tcp:4697"]
        );
        let session = AdbCommand::forward("SERIAL123", 4601, 4699);
        assert_eq!(
            session.args(),
            vec!["-s", "SERIAL123", "forward", "tcp:4601", "tcp:4699"]
        );
        let remove = AdbCommand::remove_forward("SERIAL123", 4600);
        assert_eq!(
            remove.args(),
            vec!["-s", "SERIAL123", "forward", "--remove", "tcp:4600"]
        );

        for command in [&AdbCommand::Devices, &info, &session, &remove] {
            let joined = command.args().join(" ");
            assert!(!joined.contains("kill-server"));
            assert!(!joined.contains("start-server"));
        }

        // A hostile serial is still one argv element, never split or shelled.
        let hostile_serial = "abc; rm -rf / && echo pwned";
        let hostile = AdbCommand::forward(hostile_serial, 4600, 4697);
        let args = hostile.args();
        assert_eq!(args.len(), 5);
        assert_eq!(args[1], hostile_serial);
        assert_eq!(args[0], "-s");

        let cmd = info.to_command(Path::new("adb"));
        assert_eq!(cmd.get_program(), OsStr::new("adb"));
        let arg_strings: Vec<String> = cmd
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(arg_strings, info.args());
    }

    #[test]
    fn adb_devices_parser_handles_noise_and_states() {
        let output = "* daemon not running; starting now at tcp:5037\r\n\
                      * daemon started successfully\r\n\
                      List of devices attached\r\n\
                      SYNTHETIC-0001\tdevice\r\n\
                      emulator-5554\toffline\r\n\
                      SYNTHETIC-0003\tunauthorized\r\n\
                      abc123\tno permissions (user in plugdev group); see [http://x]\r\n\
                      192.168.1.50:5555\tdevice\r\n\
                      boot1\tbootloader\r\n\
                      rec1\trecovery\r\n\
                      auth1\tauthorizing\r\n\
                      side1\tsideload\r\n\
                      adb: not found\r\n\
                      No such file or directory\r\n\
                      error: something bad\r\n\
                      \r\n\
                      lonely-serial\r\n";
        let devices = parse_adb_devices(output);
        assert_eq!(
            devices,
            vec![
                AdbDevice {
                    serial: "SYNTHETIC-0001".to_string(),
                    state: AdbDeviceState::Device
                },
                AdbDevice {
                    serial: "emulator-5554".to_string(),
                    state: AdbDeviceState::Offline
                },
                AdbDevice {
                    serial: "SYNTHETIC-0003".to_string(),
                    state: AdbDeviceState::Unauthorized
                },
                AdbDevice {
                    serial: "abc123".to_string(),
                    state: AdbDeviceState::NoPermissions
                },
                AdbDevice {
                    serial: "192.168.1.50:5555".to_string(),
                    state: AdbDeviceState::Device
                },
                AdbDevice {
                    serial: "boot1".to_string(),
                    state: AdbDeviceState::Bootloader
                },
                AdbDevice {
                    serial: "rec1".to_string(),
                    state: AdbDeviceState::Recovery
                },
                AdbDevice {
                    serial: "auth1".to_string(),
                    state: AdbDeviceState::Authorizing
                },
                AdbDevice {
                    serial: "side1".to_string(),
                    state: AdbDeviceState::Other("sideload".to_string())
                },
            ]
        );
        assert_eq!(
            ready_adb_serials(output),
            vec![
                "SYNTHETIC-0001".to_string(),
                "192.168.1.50:5555".to_string()
            ]
        );
    }

    #[test]
    fn adb_devices_parser_handles_empty_and_error_only_output() {
        assert_eq!(parse_adb_devices(""), [] as [AdbDevice; 0]);
        assert_eq!(
            parse_adb_devices("List of devices attached\n\n"),
            [] as [AdbDevice; 0]
        );
        assert_eq!(parse_adb_devices("adb: not found\n"), [] as [AdbDevice; 0]);
        assert_eq!(
            parse_adb_devices("error: cannot connect to daemon\n"),
            [] as [AdbDevice; 0]
        );
        let parsed = parse_adb_devices("SER\tdevice\nSER\tdevice\n");
        assert_eq!(parsed.len(), 2);
        assert_eq!(ready_adb_serials("SER\tdevice\nSER\tdevice\n").len(), 2);
    }

    #[test]
    fn locate_adb_reports_unavailable_for_missing_paths() {
        let err = locate_adb(Some(Path::new("definitely/missing/adb"))).unwrap_err();
        assert!(matches!(err, TransportError::AdbUnavailable(_)));
        let err = locate_adb(Some(Path::new(""))).unwrap_err();
        assert!(matches!(err, TransportError::AdbUnavailable(_)));
        let err =
            locate_adb(Some(Path::new("phone-as-webcam-transport-missing-adb-xyz"))).unwrap_err();
        assert!(matches!(err, TransportError::AdbUnavailable(_)));
    }

    #[test]
    fn run_adb_command_reports_missing_executable_and_zero_timeout() {
        let missing = Path::new("phone-as-webcam-transport-missing-adb-executable");
        let err =
            run_adb_command(missing, &AdbCommand::Devices, Duration::from_millis(200)).unwrap_err();
        assert!(matches!(err, TransportError::AdbUnavailable(_)));
        let err = run_adb_command(missing, &AdbCommand::Devices, Duration::ZERO).unwrap_err();
        assert!(matches!(err, TransportError::InvalidConfig(_)));
    }

    #[test]
    fn find_in_path_locates_executable_in_given_path_directory() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "phone-as-webcam-transport-adb-test-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let _guard = TempDirGuard(dir.clone());
        let file_name = if cfg!(windows) { "adb.exe" } else { "adb" };
        let exe = dir.join(file_name);
        std::fs::write(&exe, b"fake").expect("write fake executable");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = std::fs::metadata(&exe).expect("metadata").permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(&exe, permissions).expect("set executable bit");
        }
        let found = find_in_path(OsStr::new("adb"), Some(dir.as_os_str()));
        assert_eq!(found, Some(exe.clone()));
        let direct = locate_adb(Some(&exe)).expect("explicit file path works");
        assert_eq!(direct, exe);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o644))
                .expect("clear executable bit");
            assert!(find_in_path(OsStr::new("adb"), Some(dir.as_os_str())).is_none());
        }
    }

    #[test]
    fn read_bounded_pipe_enforces_limit_and_handles_absent_pipe() {
        let accepted = read_bounded_pipe(Some(std::io::Cursor::new(vec![1u8, 2, 3])), 3)
            .expect("within limit");
        assert_eq!(accepted, vec![1, 2, 3]);
        let err = read_bounded_pipe(Some(std::io::Cursor::new(vec![0u8; 9])), 8).unwrap_err();
        assert!(matches!(err, TransportError::OutputTooLarge { limit: 8 }));
        let missing = read_bounded_pipe::<std::io::Cursor<Vec<u8>>>(None, 8).expect("none is ok");
        assert_eq!(missing, [] as [u8; 0]);
    }

    #[derive(Default)]
    struct FakeAdb {
        log: Mutex<Vec<AdbCommand>>,
        devices_output: Mutex<String>,
        devices_error: Mutex<bool>,
        fail_remote_port: Mutex<Option<u16>>,
        block: Mutex<Option<DeviceBlock>>,
        fetch_calls: Mutex<usize>,
        on_fetch: Mutex<Option<(SocketAddr, Duration)>>,
        peers_probe: Mutex<Option<Arc<Mutex<PeerTable>>>>,
        lock_violations: std::sync::atomic::AtomicUsize,
    }

    impl FakeAdb {
        fn probe_peers(&self, peers: &Arc<Mutex<PeerTable>>) {
            *self.peers_probe.lock().expect("probe lock") = Some(Arc::clone(peers));
        }

        fn check_peer_lock(&self) {
            if let Some(peers) = self.peers_probe.lock().expect("probe lock").as_ref() {
                if peers.try_lock().is_err() {
                    self.lock_violations
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }
        }

        fn lock_violations(&self) -> usize {
            self.lock_violations
                .load(std::sync::atomic::Ordering::Relaxed)
        }

        fn set_devices(&self, output: &str) {
            *self.devices_output.lock().expect("devices lock") = output.to_string();
        }

        fn set_block(&self, block: Option<DeviceBlock>) {
            *self.block.lock().expect("block lock") = block;
        }

        fn set_devices_error(&self, fail: bool) {
            *self.devices_error.lock().expect("devices error lock") = fail;
        }

        fn set_fail_remote_port(&self, port: Option<u16>) {
            *self.fail_remote_port.lock().expect("fail lock") = port;
        }

        fn commands(&self) -> Vec<AdbCommand> {
            self.log.lock().expect("log lock").clone()
        }

        fn fetch_count(&self) -> usize {
            *self.fetch_calls.lock().expect("fetch lock")
        }
    }

    impl AdbRunner for Arc<FakeAdb> {
        fn run(&self, command: &AdbCommand) -> TransportResult<String> {
            self.check_peer_lock();
            self.log.lock().expect("log lock").push(command.clone());
            match command {
                AdbCommand::Devices => {
                    if *self.devices_error.lock().expect("devices error lock") {
                        Err(TransportError::AdbCommandFailed {
                            args: command.args(),
                            status: Some(1),
                            stderr: "injected devices failure".to_string(),
                        })
                    } else {
                        Ok(self.devices_output.lock().expect("devices lock").clone())
                    }
                }
                AdbCommand::Forward {
                    remote_port,
                    local_port,
                    ..
                } => {
                    let fail = self
                        .fail_remote_port
                        .lock()
                        .expect("fail lock")
                        .is_some_and(|port| port == *remote_port);
                    if fail {
                        Err(TransportError::AdbCommandFailed {
                            args: command.args(),
                            status: Some(1),
                            stderr: format!("injected forward failure for tcp:{local_port}"),
                        })
                    } else {
                        Ok(String::new())
                    }
                }
                AdbCommand::RemoveForward { .. } => Ok(String::new()),
            }
        }
    }

    impl DeviceInfoFetcher for Arc<FakeAdb> {
        fn fetch(&self, addr: SocketAddr, timeout: Duration) -> TransportResult<DeviceBlock> {
            self.check_peer_lock();
            *self.fetch_calls.lock().expect("fetch lock") += 1;
            *self.on_fetch.lock().expect("on_fetch lock") = Some((addr, timeout));
            self.block
                .lock()
                .expect("block lock")
                .clone()
                .ok_or(TransportError::Timeout {
                    operation: "injected device info fetch",
                })
        }
    }

    fn fake_watcher(fake: &Arc<FakeAdb>, first_port: u16) -> AdbWatcher {
        let config = AdbConfig {
            adb_path: None,
            first_port,
            poll_interval: Duration::from_millis(50),
            command_timeout: Duration::from_millis(200),
            fetch_timeout: Duration::from_millis(123),
        };
        AdbWatcher::with_parts(
            config,
            Box::new(Arc::clone(fake)),
            Box::new(Arc::clone(fake)),
        )
    }

    #[test]
    fn watcher_adds_forwards_fetches_block_merges_peer_and_cleans_own_forwards() {
        let fake = Arc::new(FakeAdb::default());
        let uid = Uid::new([0xab; 16]);
        fake.set_block(Some(DeviceBlock::android(uid.0, "Fake USB Phone")));
        fake.set_devices("List of devices attached\nSER-A\tdevice\nSER-B\toffline\n");
        let mut watcher = fake_watcher(&fake, 4600);
        let mut peers = PeerTable::new();
        let now = Instant::now();

        let report = watcher.poll(&mut peers, now);
        assert!(
            report.errors.is_empty(),
            "unexpected errors: {:?}",
            report.errors
        );
        assert_eq!(report.ready_serials, vec!["SER-A".to_string()]);
        assert_eq!(
            report.added,
            vec![TrackedAdbDevice {
                serial: "SER-A".to_string(),
                info_port: 4600,
                session_port: 4601,
                uid: None,
            }]
        );
        assert_eq!(report.peers_merged, vec![uid]);
        assert_eq!(report.removed, [] as [TrackedAdbDevice; 0]);
        assert_eq!(
            fake.commands(),
            vec![
                AdbCommand::Devices,
                AdbCommand::forward("SER-A", 4600, 4697),
                AdbCommand::forward("SER-A", 4601, 4699),
            ]
        );
        assert_eq!(fake.fetch_count(), 1);
        let (fetched_addr, fetched_timeout) = fake.on_fetch.lock().unwrap().expect("fetch called");
        assert_eq!(
            fetched_addr,
            SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 4600))
        );
        assert_eq!(fetched_timeout, Duration::from_millis(123));

        let tracked: Vec<&TrackedAdbDevice> = watcher.tracked().collect();
        assert_eq!(tracked.len(), 1);
        assert_eq!(tracked[0].uid, Some(uid));
        assert_eq!(
            tracked[0].session_addr(),
            SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 4601))
        );

        let peer = peers.get(&uid).expect("peer merged");
        assert_eq!(peer.name, "Fake USB Phone");
        assert_eq!(peer.category, 2);
        assert_eq!(peer.adb_port, Some(4601));
        assert!(peer.usb);
        assert!(peer.is_usb_link());
        assert_eq!(peer.source, PeerSource::ADB);
        assert_eq!(
            peer.session_target(),
            Some(SessionTarget::Adb(SocketAddr::V4(SocketAddrV4::new(
                Ipv4Addr::LOCALHOST,
                4601
            ))))
        );
        assert_eq!(peer.last_seen, Some(now));

        // A second identical poll does not create forwards or refetch.
        let before = fake.commands();
        let second = watcher.poll(&mut peers, now);
        assert_eq!(second.errors, [] as [String; 0]);
        assert_eq!(second.added, [] as [TrackedAdbDevice; 0]);
        assert_eq!(second.removed, [] as [TrackedAdbDevice; 0]);
        assert_eq!(second.peers_merged, [] as [Uid; 0]);
        assert_eq!(fake.fetch_count(), 1);
        assert_eq!(&fake.commands()[..before.len()], before.as_slice());
        assert_eq!(fake.commands().len(), before.len() + 1); // only the new `devices` call
        assert_eq!(fake.commands().last(), Some(&AdbCommand::Devices));

        // Shutdown removes exactly SER-A's two forwards and clears the peer.
        let shutdown = watcher.shutdown(&mut peers);
        assert_eq!(shutdown.errors, [] as [String; 0]);
        assert_eq!(
            shutdown.removed,
            vec![TrackedAdbDevice {
                serial: "SER-A".to_string(),
                info_port: 4600,
                session_port: 4601,
                uid: Some(uid),
            }]
        );
        let commands = fake.commands();
        assert_eq!(
            &commands[commands.len() - 2..],
            &[
                AdbCommand::remove_forward("SER-A", 4600),
                AdbCommand::remove_forward("SER-A", 4601),
            ]
        );
        assert!(!commands
            .iter()
            .any(|cmd| cmd.args().iter().any(|arg| arg.contains("kill-server"))));
        assert!(peers.is_empty());
        assert_eq!(watcher.tracked().count(), 0);

        // Shutdown is idempotent: no further commands and no errors.
        let count_before = fake.commands().len();
        let again = watcher.shutdown(&mut peers);
        assert_eq!(again.removed, [] as [TrackedAdbDevice; 0]);
        assert_eq!(again.errors, [] as [String; 0]);
        assert_eq!(fake.commands().len(), count_before);
    }

    #[test]
    fn watcher_replaces_removed_device_and_reuses_released_ports() {
        let fake = Arc::new(FakeAdb::default());
        let uid_a = Uid::new([0xa1; 16]);
        fake.set_devices("SER-A\tdevice\n");
        fake.set_block(Some(DeviceBlock::android(uid_a.0, "Phone A")));
        let mut watcher = fake_watcher(&fake, 4600);
        let mut peers = PeerTable::new();
        let now = Instant::now();
        let first = watcher.poll(&mut peers, now);
        assert_eq!(first.peers_merged, vec![uid_a]);

        // SER-A unplugged, SER-C plugged in during the same cycle.
        fake.set_devices("List of devices attached\nSER-C\tdevice\n");
        let second = watcher.poll(&mut peers, now);
        assert!(second.errors.is_empty(), "{:?}", second.errors);
        assert_eq!(second.removed.len(), 1);
        assert_eq!(second.removed[0].serial, "SER-A");
        assert_eq!(second.added.len(), 1);
        assert_eq!(second.added[0].serial, "SER-C");
        // Ports 4600/4601 were released before allocation, so SER-C reuses them.
        assert_eq!(second.added[0].info_port, 4600);
        assert_eq!(second.added[0].session_port, 4601);
        assert_eq!(second.peers_merged, vec![uid_a]);
        let tracked: Vec<_> = watcher.tracked().cloned().collect();
        assert_eq!(tracked.len(), 1);
        assert_eq!(tracked[0].serial, "SER-C");
        // Same UID (fake block), so the peer exists again with the ADB endpoint.
        let peer = peers.get(&uid_a).expect("peer for SER-C");
        assert_eq!(peer.adb_port, Some(4601));
        let commands = fake.commands();
        assert!(commands.contains(&AdbCommand::remove_forward("SER-A", 4600)));
        assert!(commands.contains(&AdbCommand::remove_forward("SER-A", 4601)));
        assert!(commands.contains(&AdbCommand::forward("SER-C", 4600, 4697)));
        assert!(commands.contains(&AdbCommand::forward("SER-C", 4601, 4699)));
    }

    #[test]
    fn watcher_cleans_up_first_forward_when_second_forward_fails() {
        let fake = Arc::new(FakeAdb::default());
        fake.set_devices("SER-X\tdevice\n");
        fake.set_block(Some(DeviceBlock::android([0x11; 16], "Phone X")));
        fake.set_fail_remote_port(Some(4699));
        let mut watcher = fake_watcher(&fake, 4600);
        let mut peers = PeerTable::new();
        let now = Instant::now();

        let report = watcher.poll(&mut peers, now);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(report.added, [] as [TrackedAdbDevice; 0]);
        assert_eq!(watcher.tracked().count(), 0);
        assert!(peers.is_empty());
        assert_eq!(fake.fetch_count(), 0);
        assert_eq!(
            fake.commands(),
            vec![
                AdbCommand::Devices,
                AdbCommand::forward("SER-X", 4600, 4697),
                AdbCommand::forward("SER-X", 4601, 4699),
                AdbCommand::remove_forward("SER-X", 4600),
            ]
        );

        // Failed ports stay quarantined briefly, so the retry advances to
        // fresh ports instead of spinning on the same busy pair.
        fake.set_fail_remote_port(None);
        let retry = watcher.poll(&mut peers, now);
        assert!(retry.errors.is_empty(), "{:?}", retry.errors);
        let tracked: Vec<_> = watcher.tracked().cloned().collect();
        assert_eq!(tracked.len(), 1);
        assert_eq!(tracked[0].serial, "SER-X");
        assert_eq!(tracked[0].info_port, 4602);
        assert_eq!(tracked[0].session_port, 4603);
        assert_eq!(peers.len(), 1);

        // Once the cooldown expires, the quarantined ports become available
        // again for the next device after SER-X is replaced.
        fake.set_devices("SER-Y\tdevice\n");
        let after_cooldown = watcher.poll(&mut peers, now + Duration::from_secs(31));
        assert!(
            after_cooldown.errors.is_empty(),
            "{:?}",
            after_cooldown.errors
        );
        assert_eq!(after_cooldown.added.len(), 1);
        assert_eq!(after_cooldown.added[0].serial, "SER-Y");
        assert_eq!(after_cooldown.added[0].info_port, 4600);
        assert_eq!(after_cooldown.added[0].session_port, 4601);
    }

    #[test]
    fn watcher_retries_fetch_until_block_available_and_reports_without_peer() {
        let fake = Arc::new(FakeAdb::default());
        fake.set_devices("SER-F\tdevice\n");
        fake.set_block(None);
        let mut watcher = fake_watcher(&fake, 4600);
        let mut peers = PeerTable::new();
        let now = Instant::now();

        let first = watcher.poll(&mut peers, now);
        assert_eq!(first.added.len(), 1);
        assert_eq!(first.errors.len(), 1);
        assert_eq!(first.peers_merged, [] as [Uid; 0]);
        assert!(peers.is_empty());
        assert_eq!(fake.fetch_count(), 1);
        let after_first = fake.commands().len();

        // Block becomes available: next poll retries fetch without new forwards.
        let uid = Uid::new([0xf0; 16]);
        fake.set_block(Some(DeviceBlock::new(uid.0, 2, 2, "Recovered Phone")));
        let second = watcher.poll(&mut peers, now);
        assert!(second.errors.is_empty(), "{:?}", second.errors);
        assert_eq!(second.added, [] as [TrackedAdbDevice; 0]);
        assert_eq!(second.peers_merged, vec![uid]);
        assert_eq!(fake.fetch_count(), 2);
        let new_commands = fake.commands()[after_first..].to_vec();
        assert_eq!(new_commands, vec![AdbCommand::Devices]);
        assert_eq!(peers.get(&uid).unwrap().name, "Recovered Phone");

        // Third poll does not fetch again once the UID is known.
        let third = watcher.poll(&mut peers, now);
        assert_eq!(third.errors, [] as [String; 0]);
        assert_eq!(fake.fetch_count(), 2);
    }

    #[test]
    fn watcher_keeps_state_when_devices_command_fails() {
        let fake = Arc::new(FakeAdb::default());
        let uid = Uid::new([0x22; 16]);
        fake.set_devices("SER-K\tdevice\n");
        fake.set_block(Some(DeviceBlock::android(uid.0, "Keep Me")));
        let mut watcher = fake_watcher(&fake, 4600);
        let mut peers = PeerTable::new();
        let now = Instant::now();
        watcher.poll(&mut peers, now);
        assert_eq!(peers.len(), 1);

        fake.set_devices_error(true);
        let before = fake.commands().len();
        let report = watcher.poll(&mut peers, now);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(report.ready_serials, [] as [String; 0]);
        assert_eq!(report.removed, [] as [TrackedAdbDevice; 0]);
        assert_eq!(watcher.tracked().count(), 1);
        assert_eq!(peers.get(&uid).unwrap().adb_port, Some(4601));
        let new_commands = fake.commands()[before..].to_vec();
        assert_eq!(new_commands, vec![AdbCommand::Devices]);

        // Recovery: device still present, so no new forwards or removals occur.
        fake.set_devices_error(false);
        let recovered = watcher.poll(&mut peers, now);
        assert_eq!(recovered.errors, [] as [String; 0]);
        assert_eq!(recovered.added, [] as [TrackedAdbDevice; 0]);
        assert_eq!(recovered.removed, [] as [TrackedAdbDevice; 0]);
        assert_eq!(watcher.tracked().count(), 1);
        assert_eq!(peers.get(&uid).unwrap().adb_port, Some(4601));
    }

    #[test]
    fn watcher_run_exits_on_stop_and_runs_shutdown_cleanup() {
        let fake = Arc::new(FakeAdb::default());
        let uid = Uid::new([0x33; 16]);
        fake.set_devices("SER-R\tdevice\n");
        fake.set_block(Some(DeviceBlock::android(uid.0, "Run Phone")));
        let config = AdbConfig {
            adb_path: None,
            first_port: 4610,
            poll_interval: Duration::from_millis(60),
            command_timeout: Duration::from_millis(200),
            fetch_timeout: Duration::from_millis(200),
        };
        let mut watcher = AdbWatcher::with_parts(
            config,
            Box::new(Arc::clone(&fake)),
            Box::new(Arc::clone(&fake)),
        );
        let peers = Arc::new(Mutex::new(PeerTable::new()));
        fake.probe_peers(&peers);
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_for_thread = Arc::clone(&stop);
        let peers_for_thread = Arc::clone(&peers);
        let handle = std::thread::spawn(move || watcher.run(&peers_for_thread, &stop_for_thread));

        // Wait briefly for at least one poll (bounded busy loop, no sleep).
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let has_forward = fake
                .commands()
                .contains(&AdbCommand::forward("SER-R", 4610, 4697));
            if has_forward || Instant::now() >= deadline {
                break;
            }
            std::thread::yield_now();
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let report: AdbPollReport = handle.join().expect("watcher thread");
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.removed.len(), 1);
        assert_eq!(report.removed[0].serial, "SER-R");
        let commands = fake.commands();
        assert!(commands.contains(&AdbCommand::forward("SER-R", 4610, 4697)));
        assert!(commands.contains(&AdbCommand::forward("SER-R", 4611, 4699)));
        assert!(commands.contains(&AdbCommand::remove_forward("SER-R", 4610)));
        assert!(commands.contains(&AdbCommand::remove_forward("SER-R", 4611)));
        assert_eq!(
            fake.lock_violations(),
            0,
            "peer mutex held during adb/TCP I/O"
        );
        let guard = peers.lock().expect("peers lock");
        assert!(guard.is_empty());
    }

    #[test]
    fn watcher_tracks_multiple_devices_with_disjoint_port_pairs() {
        let fake = Arc::new(FakeAdb::default());
        let uid_a = Uid::new([0x41; 16]);
        fake.set_devices("SER-1\tdevice\nSER-2\tdevice\nSER-3\toffline\n");
        // Fetch returns a fixed block; both devices merge into the same UID in
        // this fake, so verify ports/tracking rather than peer count.
        fake.set_block(Some(DeviceBlock::android(uid_a.0, "Multi")));
        let mut watcher = fake_watcher(&fake, 4600);
        let mut peers = PeerTable::new();
        let report = watcher.poll(&mut peers, Instant::now());
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.added.len(), 2);
        assert_eq!(report.added[0].info_port, 4600);
        assert_eq!(report.added[0].session_port, 4601);
        assert_eq!(report.added[1].info_port, 4602);
        assert_eq!(report.added[1].session_port, 4603);
        let tracked: Vec<_> = watcher.tracked().cloned().collect();
        assert_eq!(tracked.len(), 2);
        assert_eq!(tracked[0].serial, "SER-1");
        assert_eq!(tracked[1].serial, "SER-2");
    }

    #[test]
    fn watcher_refreshes_known_peer_and_remerges_if_pruned() {
        let fake = Arc::new(FakeAdb::default());
        let uid = Uid::new([0x51; 16]);
        fake.set_devices("SER-P\tdevice\n");
        fake.set_block(Some(DeviceBlock::android(uid.0, "Cached Phone")));
        let mut watcher = fake_watcher(&fake, 4600);
        let mut peers = PeerTable::new();
        let t0 = Instant::now();
        let first = watcher.poll(&mut peers, t0);
        assert_eq!(first.errors, [] as [String; 0]);
        assert_eq!(fake.fetch_count(), 1);
        assert_eq!(peers.get(&uid).unwrap().last_seen, Some(t0));

        // A later poll refreshes last_seen without re-fetching or forwarding.
        let t1 = t0 + Duration::from_secs(4);
        let second = watcher.poll(&mut peers, t1);
        assert_eq!(second.errors, [] as [String; 0]);
        assert_eq!(second.peers_merged, [] as [Uid; 0]);
        assert_eq!(fake.fetch_count(), 1);
        assert_eq!(peers.get(&uid).unwrap().last_seen, Some(t1));
        // With last_seen refreshed, pruning at t1+4s (age 4s < 5s) keeps it.
        assert_eq!(
            peers.prune(t1 + Duration::from_secs(4), Duration::from_secs(5)),
            [] as [crate::Peer; 0]
        );

        // If the peer is removed externally (e.g. pruned after a long stall),
        // the next poll re-merges it from the cached block.
        assert_eq!(
            peers
                .prune(t1 + Duration::from_secs(10), Duration::from_secs(5))
                .len(),
            1
        );
        assert!(peers.is_empty());
        let t2 = t1 + Duration::from_secs(10);
        let third = watcher.poll(&mut peers, t2);
        assert!(third.errors.is_empty(), "{:?}", third.errors);
        assert_eq!(third.added, [] as [TrackedAdbDevice; 0]);
        assert_eq!(third.removed, [] as [TrackedAdbDevice; 0]);
        assert_eq!(third.peers_merged, [] as [Uid; 0]);
        assert_eq!(fake.fetch_count(), 1);
        let peer = peers.get(&uid).expect("peer recreated from cached block");
        assert_eq!(peer.name, "Cached Phone");
        assert_eq!(peer.adb_port, Some(4601));
        assert_eq!(peer.source, PeerSource::ADB);
        assert_eq!(peer.last_seen, Some(t2));
    }

    #[test]
    fn watcher_removing_one_of_two_serials_sharing_uid_falls_back_to_other() {
        let fake = Arc::new(FakeAdb::default());
        let uid = Uid::new([0x61; 16]);
        fake.set_block(Some(DeviceBlock::android(uid.0, "Shared UID Phone")));
        fake.set_devices("SYNTHETIC-A\tdevice\nSYNTHETIC-B\tdevice\n");
        let mut watcher = fake_watcher(&fake, 4600);
        let mut peers = PeerTable::new();
        let t0 = Instant::now();
        let first = watcher.poll(&mut peers, t0);
        assert!(first.errors.is_empty(), "{:?}", first.errors);
        assert_eq!(first.added.len(), 2);
        assert_eq!(first.added[0].session_port, 4601);
        assert_eq!(first.added[1].session_port, 4603);
        // The most recently merged serial (B) owns the ADB endpoint.
        assert_eq!(peers.get(&uid).unwrap().adb_port, Some(4603));

        // Unplug B while A remains attached: ownership falls back to A.
        fake.set_devices("SYNTHETIC-A\tdevice\n");
        let second = watcher.poll(&mut peers, t0 + Duration::from_secs(1));
        assert!(second.errors.is_empty(), "{:?}", second.errors);
        assert_eq!(second.removed.len(), 1);
        assert_eq!(second.removed[0].serial, "SYNTHETIC-B");
        let peer = peers.get(&uid).expect("peer kept for attached serial A");
        assert_eq!(peer.adb_port, Some(4601));
        assert!(peer.usb);
        assert_eq!(peer.source, PeerSource::ADB);
        let tracked: Vec<_> = watcher.tracked().cloned().collect();
        assert_eq!(tracked.len(), 1);
        assert_eq!(tracked[0].serial, "SYNTHETIC-A");

        // Unplug A: no serial remains for this UID, so the ADB-only peer goes.
        fake.set_devices("List of devices attached\n");
        let third = watcher.poll(&mut peers, t0 + Duration::from_secs(2));
        assert!(third.errors.is_empty(), "{:?}", third.errors);
        assert_eq!(third.removed.len(), 1);
        assert_eq!(third.removed[0].serial, "SYNTHETIC-A");
        assert!(peers.is_empty());
    }

    #[test]
    fn watcher_removing_all_shared_uid_serials_does_not_bump_surviving_peer_timestamp() {
        let fake = Arc::new(FakeAdb::default());
        let uid = Uid::new([0x62; 16]);
        let block = DeviceBlock::android(uid.0, "Shared UID Phone");
        fake.set_block(Some(block.clone()));
        fake.set_devices("SYNTHETIC-A\tdevice\nSYNTHETIC-B\tdevice\n");
        let mut watcher = fake_watcher(&fake, 4600);
        let mut peers = PeerTable::new();
        let t0 = Instant::now();
        let first = watcher.poll(&mut peers, t0);
        assert!(first.errors.is_empty(), "{:?}", first.errors);
        assert_eq!(first.added.len(), 2);

        // A UDP advertisement also references the same peer at a known time.
        let udp_seen = t0 + Duration::from_secs(1);
        peers.upsert_device_block(
            SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(10, 0, 0, 9), 55555)),
            &block,
            udp_seen,
        );
        assert_eq!(peers.get(&uid).unwrap().last_seen, Some(udp_seen));
        assert_eq!(peers.get(&uid).unwrap().adb_port, Some(4603));

        // Both serials disappear in the same poll: no transient ownership
        // transfer to B, and no spurious last_seen bump on the UDP peer.
        fake.set_devices("List of devices attached\n");
        let second = watcher.poll(&mut peers, t0 + Duration::from_secs(5));
        assert!(second.errors.is_empty(), "{:?}", second.errors);
        assert_eq!(second.removed.len(), 2);
        let peer = peers.get(&uid).expect("UDP peer survives");
        assert_eq!(peer.ipv4.unwrap().port(), 4699);
        assert!(peer.adb_port.is_none());
        assert!(!peer.usb);
        assert_eq!(peer.source, PeerSource::UDP);
        assert_eq!(peer.last_seen, Some(udp_seen));
        assert!(watcher.tracked().next().is_none());
    }
}
