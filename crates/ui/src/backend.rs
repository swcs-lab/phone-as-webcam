//! Background session lifecycle for the GUI.
//!
//! Each Connect spawns a named thread running
//! [`phone_as_webcam_host::run_session_ui`]. The UI thread only polls
//! [`Backend::poll`] (never blocking) and sends [`ControlCommand`]s through
//! the session's [`UiHandle`]. Finished session threads are joined on a small
//! detached reaper thread so the UI thread never blocks on thread teardown.

use std::{
    sync::{
        mpsc::{
            self,
            Receiver,
            RecvTimeoutError,
            TryRecvError,
        },
        Arc,
        Mutex,
        PoisonError,
    },
    thread::{
        self,
        JoinHandle,
    },
    time::Duration,
};

use phone_as_webcam_host::{
    new_ui_session,
    run_session_ui,
    ControlCommand,
    HostConfig,
    HostError,
    PreviewFrame,
    RunSummary,
    StopReason,
    UiHandle,
    UiSnapshot,
};

use crate::model::valid_nv12_layout;

/// Most recent preview frame shared between the UI thread (writer) and the
/// GPU renderer (reader). `seq` changes whenever the displayed frame changes,
/// including when it is cleared back to the placeholder.
#[derive(Debug, Default)]
struct SlotInner {
    seq: u64,
    frame: Option<PreviewFrame>,
}

/// Thread-safe preview hand-off slot.
#[derive(Debug, Default)]
pub struct PreviewSlot {
    inner: Mutex<SlotInner>,
}

impl PreviewSlot {
    /// Creates an empty slot.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Replaces the displayed frame and returns the new sequence number.
    pub fn publish(&self, frame: PreviewFrame) -> u64 {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.seq = inner.seq.wrapping_add(1);
        inner.frame = Some(frame);
        inner.seq
    }

    /// Clears the displayed frame (only bumping `seq` when one was shown).
    pub fn clear(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if inner.frame.take().is_some() {
            inner.seq = inner.seq.wrapping_add(1);
        }
    }

    /// Current sequence number and frame (cheap `Arc` clone of the pixel data).
    pub fn latest(&self) -> (u64, Option<PreviewFrame>) {
        let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        (inner.seq, inner.frame.clone())
    }
}

/// What one [`Backend::poll`] found.
#[derive(Debug, Default)]
pub struct PollOutcome {
    /// Whether the session thread is still running.
    pub active: bool,
    /// Whether a clean Stop was requested and is still being processed.
    pub stopping: bool,
    /// Latest host snapshot (present while active and on the completion tick).
    pub snapshot: Option<UiSnapshot>,
    /// A preview frame was published or the preview was cleared.
    pub preview_updated: bool,
    /// Dimensions of the newly published frame (`None` when cleared/invalid).
    pub preview_dims: Option<(u32, u32)>,
    /// Set exactly once when the session thread finishes.
    pub completion: Option<Completion>,
}

/// Terminal report of one session thread.
#[derive(Debug, Clone)]
pub struct Completion {
    pub generation: u64,
    pub endpoint: String,
    pub stop_reason: Option<StopReason>,
    pub error: Option<String>,
    pub passcode_required: bool,
    pub summary: Option<RunSummary>,
}

struct ActiveSession {
    generation: u64,
    handle: UiHandle,
    done: Receiver<Result<RunSummary, HostError>>,
    join: Option<JoinHandle<()>>,
}

struct Inner {
    next_generation: u64,
    active: Option<ActiveSession>,
    stopping: bool,
    preview_seq_seen: u64,
    invalid_preview_warned: bool,
}

#[allow(clippy::large_enum_variant)]
enum Received {
    Finished(Result<RunSummary, HostError>),
    Empty,
    Disconnected,
}

/// Session controller owned by the UI (behind an `Arc`).
pub struct Backend {
    inner: Mutex<Inner>,
    preview: Arc<PreviewSlot>,
}

impl Backend {
    /// Creates a backend with no active session.
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                next_generation: 0,
                active: None,
                stopping: false,
                preview_seq_seen: 0,
                invalid_preview_warned: false,
            }),
            preview: PreviewSlot::new(),
        })
    }

    /// Slot the GPU renderer reads frames from.
    pub fn preview_slot(&self) -> Arc<PreviewSlot> {
        Arc::clone(&self.preview)
    }

    /// Starts a session thread. Fails if one is already running or the thread
    /// cannot be spawned.
    pub fn start(&self, config: &HostConfig) -> Result<u64, String> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if inner.active.is_some() {
            return Err("a session is already running".to_owned());
        }
        if config.connect.trim().is_empty() {
            return Err("endpoint is required".to_owned());
        }

        let (handle, runtime) = new_ui_session(config.connect.clone());
        let (done_tx, done_rx) = mpsc::channel();
        let generation = inner.next_generation.wrapping_add(1);
        let thread_config = config.clone();
        let thread_name = format!("pw-session-{generation}");
        let join = thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                let result = run_session_ui(&thread_config, runtime);
                // The UI thread learns about completion from this message and
                // joins this thread on a reaper thread.
                let _ = done_tx.send(result);
            })
            .map_err(|error| format!("failed to start session thread: {error}"))?;

        inner.next_generation = generation;
        inner.stopping = false;
        inner.preview_seq_seen = 0;
        inner.invalid_preview_warned = false;
        inner.active = Some(ActiveSession {
            generation,
            handle,
            done: done_rx,
            join: Some(join),
        });
        self.preview.clear();
        log::info!("session {generation} started for {}", config.connect);
        Ok(generation)
    }

    /// Requests a clean disconnect. Once the handshake has started the host's
    /// control loop, the session thread finishes within roughly one socket
    /// read timeout (the GUI configures `read_timeout_ms = 100`) and `poll`
    /// reports the completion; before the handshake (still `Connecting`) the
    /// host polls the command channel each read cycle for Stop, so it still
    /// stops within about one read timeout while waiting for the phone's
    /// format list. Only the initial blocking TCP connect (up to
    /// `connect_timeout_ms`, 5 s per resolved address) cannot be interrupted.
    pub fn stop(&self) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((generation, handle)) = inner
            .active
            .as_ref()
            .map(|active| (active.generation, active.handle.clone()))
        else {
            return Err("no active session".to_owned());
        };
        if inner.stopping {
            return Ok(());
        }
        inner.stopping = true;
        let result = handle.send(ControlCommand::Stop);
        match &result {
            Ok(()) => log::info!("session {generation} stop requested"),
            Err(error) => log::warn!("session {generation} stop send failed: {error}"),
        }
        result
    }

    /// Sends a control command to the running session.
    pub fn send(&self, command: ControlCommand) -> Result<(), String> {
        let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(active) = inner.active.as_ref() else {
            return Err("no active session".to_owned());
        };
        if inner.stopping {
            return Err("session is stopping".to_owned());
        }
        active.handle.send(command)
    }

    /// Non-blocking poll of the active session. Returns the default (idle)
    /// outcome when no session is running.
    pub fn poll(&self) -> PollOutcome {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let received = match inner.active.as_ref() {
            Some(active) => match active.done.try_recv() {
                Ok(result) => Received::Finished(result),
                Err(TryRecvError::Empty) => Received::Empty,
                Err(TryRecvError::Disconnected) => Received::Disconnected,
            },
            None => return PollOutcome::default(),
        };

        match received {
            Received::Empty => {
                let handle = inner.active.as_ref().map(|active| active.handle.clone());
                let Some(handle) = handle else {
                    return PollOutcome::default();
                };
                let snapshot = handle.snapshot();
                let hub = handle.preview();
                let seq = hub.seq();
                let mut preview_updated = false;
                let mut preview_dims = None;
                if seq != inner.preview_seq_seen {
                    inner.preview_seq_seen = seq;
                    if let Some(frame) = handle.latest_preview() {
                        if valid_nv12_layout(frame.width, frame.height, frame.data.len()) {
                            preview_dims = Some((frame.width, frame.height));
                            self.preview.publish(frame);
                            preview_updated = true;
                        } else if !inner.invalid_preview_warned {
                            // Keep the last valid frame displayed instead of
                            // replacing it with a corrupt/incomplete one.
                            inner.invalid_preview_warned = true;
                            log::warn!(
                                "ignoring preview frame with invalid NV12 layout: {}x{} ({} bytes)",
                                frame.width,
                                frame.height,
                                frame.data.len()
                            );
                        }
                    }
                }
                PollOutcome {
                    active: true,
                    stopping: inner.stopping,
                    snapshot: Some(snapshot),
                    preview_updated,
                    preview_dims,
                    completion: None,
                }
            }
            Received::Finished(result) => self.finish_session(&mut inner, result, false),
            Received::Disconnected => {
                let error = HostError::Protocol("session thread exited unexpectedly".to_owned());
                self.finish_session(&mut inner, Err(error), true)
            }
        }
    }

    fn finish_session(
        &self,
        inner: &mut Inner,
        result: Result<RunSummary, HostError>,
        thread_died: bool,
    ) -> PollOutcome {
        let Some(active) = inner.active.take() else {
            return PollOutcome::default();
        };
        let snapshot = active.handle.snapshot();
        let passcode_required = snapshot.passcode_required
            || matches!(&result, Err(HostError::PasscodeRequired { .. }));

        let (error, stop_reason, summary) = match result {
            Ok(summary) => {
                let reason = summary.stop_reason;
                (None, Some(reason), Some(summary))
            }
            Err(err) => {
                let reason = snapshot.summary.as_ref().map(|s| s.stop_reason);
                (Some(err.to_string()), reason, snapshot.summary.clone())
            }
        };
        if thread_died {
            log::error!("session {} thread ended unexpectedly", active.generation);
        } else if let Some(err) = &error {
            log::warn!("session {} failed: {err}", active.generation);
        } else {
            log::info!(
                "session {} finished ({})",
                active.generation,
                stop_reason.map_or_else(|| "closed".to_owned(), |r| r.to_string())
            );
        }

        self.preview.clear();
        spawn_reaper(active.join);
        inner.stopping = false;
        inner.preview_seq_seen = 0;
        inner.invalid_preview_warned = false;
        let completion = Completion {
            generation: active.generation,
            endpoint: snapshot.endpoint.clone(),
            stop_reason,
            error,
            passcode_required,
            summary,
        };
        PollOutcome {
            active: false,
            stopping: false,
            snapshot: Some(snapshot),
            preview_updated: true,
            preview_dims: None,
            completion: Some(completion),
        }
    }

    /// Stops any running session and waits up to `timeout` for the session
    /// thread to finish (used by the app-quit handler so the TCP session and
    /// shared-memory publisher are released cleanly). Returns a short report.
    pub fn shutdown(&self, timeout: Duration) -> Option<String> {
        let active = {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(active) = inner.active.as_ref() {
                let _ = active.handle.send(ControlCommand::Stop);
            }
            inner.stopping = false;
            inner.active.take()
        };
        let active = active?;
        let ActiveSession {
            generation,
            handle,
            done,
            mut join,
        } = active;
        match done.recv_timeout(timeout) {
            Ok(result) => {
                let report = match result {
                    Ok(summary) => {
                        format!("session {generation} stopped ({})", summary.stop_reason)
                    }
                    Err(error) => format!("session {generation} stopped with error: {error}"),
                };
                log::info!("shutdown: {report}");
                spawn_reaper(join.take());
                self.preview.clear();
                return Some(report);
            }
            Err(RecvTimeoutError::Disconnected) => {
                spawn_reaper(join.take());
                self.preview.clear();
                return Some(format!("session {generation} thread ended"));
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        // Timed out (for example a slow peer): hand the join to a reaper while
        // keeping the handle alive so Stop stays deliverable; the process is
        // exiting right after this anyway.
        log::warn!("shutdown: session {generation} still winding down after {timeout:?}");
        let join = join.take();
        spawn_reaper_with_handle(join, handle);
        self.preview.clear();
        Some(format!("session {generation} stop requested"))
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(active) = inner.active.take() {
            let _ = active.handle.send(ControlCommand::Stop);
            // Keep the handle (and thus the command channel) alive until the
            // detached thread observes Stop and exits.
            spawn_reaper_with_handle(active.join, active.handle);
        }
    }
}

/// Joins a finished session thread off the UI thread.
fn spawn_reaper(join: Option<JoinHandle<()>>) {
    let Some(join) = join else {
        return;
    };
    let spawned = thread::Builder::new()
        .name("pw-session-reaper".to_owned())
        .spawn(move || {
            if join.join().is_err() {
                log::error!("session thread panicked");
            }
        });
    if let Err(error) = spawned {
        // The session thread already sent its result (or is exiting); the
        // JoinHandle is dropped, detaching it.
        log::warn!("failed to spawn session reaper: {error}");
    }
}

/// Reaper that keeps a [`UiHandle`] alive while joining (teardown path).
fn spawn_reaper_with_handle(join: Option<JoinHandle<()>>, handle: UiHandle) {
    let Some(join) = join else {
        return;
    };
    let spawned = thread::Builder::new()
        .name("pw-session-reaper".to_owned())
        .spawn(move || {
            let _keep_handle = handle;
            if join.join().is_err() {
                log::error!("session thread panicked");
            }
        });
    if let Err(error) = spawned {
        log::warn!("failed to spawn teardown reaper: {error}");
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    fn frame(width: u32, height: u32, marker: u8) -> PreviewFrame {
        let len = (width * height * 3 / 2) as usize;
        PreviewFrame {
            width,
            height,
            pts_seconds: f32::from(marker),
            received_at: Instant::now(),
            data: Arc::new(vec![marker; len]),
        }
    }

    #[test]
    fn preview_slot_tracks_sequence_and_clear() {
        let slot = PreviewSlot::new();
        assert_eq!(slot.latest().0, 0);
        assert!(slot.latest().1.is_none());

        // Clearing an empty slot does not bump the sequence.
        slot.clear();
        assert_eq!(slot.latest().0, 0);

        let seq1 = slot.publish(frame(4, 2, 1));
        assert_eq!(seq1, 1);
        let (seq, latest) = slot.latest();
        assert_eq!(seq, 1);
        assert_eq!(latest.unwrap().width, 4);

        let seq2 = slot.publish(frame(6, 4, 2));
        assert_eq!(seq2, 2);
        assert_eq!(slot.latest().1.unwrap().height, 4);

        slot.clear();
        let (seq, latest) = slot.latest();
        assert_eq!(seq, 3);
        assert!(latest.is_none());

        // Clearing again is a no-op for the sequence.
        slot.clear();
        assert_eq!(slot.latest().0, 3);
    }

    #[test]
    fn backend_poll_is_idle_without_session() {
        let backend = Backend::new();
        let outcome = backend.poll();
        assert!(!outcome.active);
        assert!(outcome.snapshot.is_none());
        assert!(outcome.completion.is_none());
        assert!(backend.stop().is_err());
        assert!(backend.send(ControlCommand::Stop).is_err());
    }

    #[test]
    fn backend_rejects_empty_endpoint() {
        let backend = Backend::new();
        let cfg = HostConfig {
            connect: "   ".to_owned(),
            ..HostConfig::default()
        };
        assert!(backend.start(&cfg).is_err());
    }

    #[test]
    fn backend_session_to_closed_port_completes_with_error() {
        // Port 1 on loopback is closed; connecting must fail quickly and the
        // completion report must carry the error while `active` stays true
        // only until the poll that observes it.
        let backend = Backend::new();
        let cfg = HostConfig {
            connect: "127.0.0.1:1".to_owned(),
            seconds: None,
            read_timeout_ms: 100,
            connect_timeout_ms: 500,
            ..HostConfig::default()
        };
        let generation = backend.start(&cfg).expect("session thread starts");
        assert_eq!(generation, 1);

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut completion = None;
        while Instant::now() < deadline {
            let outcome = backend.poll();
            if let Some(done) = outcome.completion {
                completion = Some(done);
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let done = completion.expect("completion reported");
        assert_eq!(done.generation, 1);
        assert_eq!(done.endpoint, "127.0.0.1:1");
        assert!(done.error.is_some(), "closed port must report an error");
        assert!(!done.passcode_required);
        // Idle again after completion.
        let after = backend.poll();
        assert!(!after.active);
        assert!(after.completion.is_none());
        assert_eq!(backend.preview.latest().0, 0);
    }
}
