//! Byte-bounded compressed-video queue with overflow drop-to-next-IDR behavior.

use std::{
    collections::VecDeque,
    sync::{
        Condvar,
        Mutex,
        PoisonError,
    },
    time::{
        Duration,
        Instant,
    },
};

use crate::{
    latency::FrameTrace,
    media::{
        AccessUnitInfo,
        AccessUnitKind,
    },
};

/// A compressed `0x08` access unit waiting for the video worker.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoChunk {
    pub pts_seconds: f32,
    pub data: Vec<u8>,
    pub info: AccessUnitInfo,
    pub received_at: Instant,
    /// Per-frame latency trace (only set when `--profile-latency` is enabled).
    pub trace: Option<FrameTrace>,
}

/// Work item consumed by the video worker.
#[derive(Debug, Clone, PartialEq)]
pub enum VideoQueueItem {
    /// Decode this access unit.
    Frame(VideoChunk),
    /// Do not decode; only acknowledge this timestamp to keep phone pacing alive.
    DropAck { pts_seconds: f32 },
    /// Capacity overflowed and queued frames were discarded; the video worker
    /// must reset decoder state before decoding the next IDR. Emitted in both
    /// ack modes (unlike `DropAck`, which is suppressed in receive-ack mode).
    Reset,
}

/// Outcome of [`VideoQueue::push`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushResult {
    Pushed,
    /// Not queued because the queue is waiting for a new IDR after an overflow.
    DroppedUntilIdr,
    /// Capacity was exceeded; existing queued frames were discarded (config
    /// frames retained where possible), and the incoming unit was either queued
    /// (if a keyframe/config) or dropped.
    OverflowEvicted,
    /// Queue has been closed.
    RejectedClosed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QueueStats {
    pub queued_bytes: usize,
    pub pending_items: usize,
    pub max_queued_bytes: usize,
    pub dropped_frames: u64,
    pub overflow_events: u64,
}

struct Inner {
    items: VecDeque<VideoQueueItem>,
    queued_bytes: usize,
    needs_idr: bool,
    emit_drop_acks: bool,
    closed: bool,
    dropped_frames: u64,
    overflow_events: u64,
    max_queued_bytes: usize,
}

fn push_drop_ack(inner: &mut Inner, pts_seconds: f32) {
    if let Some(VideoQueueItem::DropAck { pts_seconds: last }) = inner.items.back_mut() {
        *last = pts_seconds;
    } else {
        inner
            .items
            .push_back(VideoQueueItem::DropAck { pts_seconds });
    }
}

/// Byte-bounded compressed video queue.
///
/// `push` never blocks the RX thread. On true byte-capacity overflow, queued
/// non-config frames are evicted and (when `emit_drop_acks` is enabled) replaced
/// by coalesced `DropAck` markers; the queue enters "waiting for IDR" mode and
/// drops subsequent non-IDR/non-config units until a keyframe arrives. Queued
/// config-only frames and a single oversized IDR are retained so recovery does
/// not require SPS/PPS re-transmission or a larger queue.
pub struct VideoQueue {
    capacity: usize,
    inner: Mutex<Inner>,
    not_empty: Condvar,
}

impl VideoQueue {
    /// Create a queue that emits `DropAck` markers for dropped frames.
    #[must_use]
    pub fn new(capacity_bytes: usize) -> Self {
        Self::new_with_drop_acks(capacity_bytes, true)
    }

    /// Create a queue, optionally suppressing `DropAck` markers (receive-ack mode).
    #[must_use]
    pub fn new_with_drop_acks(capacity_bytes: usize, emit_drop_acks: bool) -> Self {
        Self {
            capacity: capacity_bytes,
            inner: Mutex::new(Inner {
                items: VecDeque::new(),
                queued_bytes: 0,
                needs_idr: false,
                emit_drop_acks,
                closed: false,
                dropped_frames: 0,
                overflow_events: 0,
                max_queued_bytes: 0,
            }),
            not_empty: Condvar::new(),
        }
    }

    #[must_use]
    pub const fn capacity_bytes(&self) -> usize {
        self.capacity
    }

    /// Enqueue an access unit without blocking.
    pub fn push(&self, chunk: VideoChunk) -> PushResult {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if inner.closed {
            return PushResult::RejectedClosed;
        }

        if inner.needs_idr
            && !matches!(
                chunk.info.kind,
                AccessUnitKind::Idr | AccessUnitKind::ConfigOnly
            )
        {
            inner.dropped_frames = inner.dropped_frames.saturating_add(1);
            if inner.emit_drop_acks {
                push_drop_ack(&mut inner, chunk.pts_seconds);
            }
            self.not_empty.notify_one();
            return PushResult::DroppedUntilIdr;
        }

        let len = chunk.data.len();
        if inner.queued_bytes.saturating_add(len) > self.capacity {
            inner.overflow_events = inner.overflow_events.saturating_add(1);
            inner.needs_idr = true;
            let old = std::mem::take(&mut inner.items);
            inner.queued_bytes = 0;

            // Retain queued config-only frames; drop everything else and
            // coalesce drop markers for the evicted timestamps.
            let mut retained_configs: Vec<VideoChunk> = Vec::new();
            let mut dropped_pts: Option<f32> = None;
            for item in old {
                match item {
                    VideoQueueItem::Frame(f) if f.info.kind == AccessUnitKind::ConfigOnly => {
                        retained_configs.push(f);
                    }
                    VideoQueueItem::Frame(f) => {
                        inner.dropped_frames = inner.dropped_frames.saturating_add(1);
                        dropped_pts = Some(f.pts_seconds);
                    }
                    VideoQueueItem::DropAck { pts_seconds } => {
                        if dropped_pts.is_none() {
                            dropped_pts = Some(pts_seconds);
                        }
                    }
                    VideoQueueItem::Reset => {}
                }
            }
            let config_bytes: usize = retained_configs.iter().map(|c| c.data.len()).sum();
            if config_bytes > self.capacity {
                retained_configs.clear();
            }

            let incoming_kind = chunk.info.kind;
            let keep_incoming = match incoming_kind {
                AccessUnitKind::Idr | AccessUnitKind::ConfigOnly => {
                    len <= self.capacity || incoming_kind == AccessUnitKind::Idr
                }
                _ => false,
            };
            if !keep_incoming {
                inner.dropped_frames = inner.dropped_frames.saturating_add(1);
                dropped_pts = Some(chunk.pts_seconds);
            }
            // The overflow is an epoch break for the decoder regardless of the
            // ack mode, so emit an explicit reset marker before anything that
            // follows (drop-ack, retained config, or the incoming keyframe).
            inner.items.push_back(VideoQueueItem::Reset);
            if inner.emit_drop_acks {
                if let Some(pts_seconds) = dropped_pts {
                    inner
                        .items
                        .push_back(VideoQueueItem::DropAck { pts_seconds });
                }
            }
            for config in retained_configs {
                inner.queued_bytes = inner.queued_bytes.saturating_add(config.data.len());
                inner.items.push_back(VideoQueueItem::Frame(config));
            }
            if keep_incoming {
                let is_idr = incoming_kind == AccessUnitKind::Idr;
                inner.queued_bytes = inner.queued_bytes.saturating_add(len);
                inner.items.push_back(VideoQueueItem::Frame(chunk));
                if is_idr {
                    inner.needs_idr = false;
                }
            }
            inner.max_queued_bytes = inner.max_queued_bytes.max(inner.queued_bytes);
            self.not_empty.notify_one();
            return PushResult::OverflowEvicted;
        }

        let is_idr = matches!(chunk.info.kind, AccessUnitKind::Idr);
        inner.queued_bytes = inner.queued_bytes.saturating_add(len);
        inner.max_queued_bytes = inner.max_queued_bytes.max(inner.queued_bytes);
        inner.items.push_back(VideoQueueItem::Frame(chunk));
        if is_idr {
            inner.needs_idr = false;
        }
        self.not_empty.notify_one();
        PushResult::Pushed
    }

    /// Drop queued compressed frames and enqueue a `Reset` marker so the
    /// decoder resets before the next IDR. Used for host-initiated mid-stream
    /// `0x0b` format changes (in-flight old-encoder frames are discarded).
    /// Returns false when the queue is already closed.
    pub fn request_epoch_reset(&self) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if inner.closed {
            return false;
        }
        let dropped = inner.items.len();
        inner.items.clear();
        inner.queued_bytes = 0;
        inner.dropped_frames = inner.dropped_frames.saturating_add(dropped as u64);
        inner.items.push_back(VideoQueueItem::Reset);
        self.not_empty.notify_one();
        true
    }

    /// Wait up to `timeout` for the next item. Returns `None` on timeout or when
    /// the queue is closed.
    pub fn pop(&self, timeout: Duration) -> Option<VideoQueueItem> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if inner.closed {
                return None;
            }
            if let Some(item) = inner.items.pop_front() {
                if let VideoQueueItem::Frame(f) = &item {
                    let len = f.data.len();
                    inner.queued_bytes = inner.queued_bytes.saturating_sub(len);
                }
                return Some(item);
            }
            let (guard, wait) = self
                .not_empty
                .wait_timeout(inner, timeout)
                .unwrap_or_else(PoisonError::into_inner);
            inner = guard;
            if wait.timed_out() && inner.items.is_empty() {
                return None;
            }
        }
    }

    /// Close the queue, discarding pending items and waking waiters.
    pub fn close(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.closed = true;
        inner.items.clear();
        inner.queued_bytes = 0;
        self.not_empty.notify_all();
    }

    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .closed
    }

    #[must_use]
    pub fn stats(&self) -> QueueStats {
        let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        QueueStats {
            queued_bytes: inner.queued_bytes,
            pending_items: inner.items.len(),
            max_queued_bytes: inner.max_queued_bytes,
            dropped_frames: inner.dropped_frames,
            overflow_events: inner.overflow_events,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(kind: AccessUnitKind, pts: f32, len: usize) -> VideoChunk {
        VideoChunk {
            pts_seconds: pts,
            data: vec![0u8; len],
            info: AccessUnitInfo::simple(kind),
            received_at: Instant::now(),
            trace: None,
        }
    }

    #[test]
    fn fifo_order_and_byte_accounting() {
        let q = VideoQueue::new(100);
        assert_eq!(
            q.push(chunk(AccessUnitKind::ConfigOnly, 1.0, 10)),
            PushResult::Pushed
        );
        assert_eq!(
            q.push(chunk(AccessUnitKind::Idr, 1.0, 30)),
            PushResult::Pushed
        );
        assert_eq!(
            q.push(chunk(AccessUnitKind::NonIdr, 1.03, 20)),
            PushResult::Pushed
        );
        let s = q.stats();
        assert_eq!(s.queued_bytes, 60);
        assert_eq!(s.pending_items, 3);

        let first = q.pop(Duration::from_millis(10)).unwrap();
        let second = q.pop(Duration::from_millis(10)).unwrap();
        let third = q.pop(Duration::from_millis(10)).unwrap();
        match (first, second, third) {
            (VideoQueueItem::Frame(af), VideoQueueItem::Frame(bf), VideoQueueItem::Frame(cf)) => {
                assert_eq!(af.info.kind, AccessUnitKind::ConfigOnly);
                assert_eq!(bf.info.kind, AccessUnitKind::Idr);
                assert_eq!(cf.info.kind, AccessUnitKind::NonIdr);
            }
            _ => panic!("unexpected item kinds"),
        }
        assert_eq!(q.stats().queued_bytes, 0);
        assert_eq!(q.stats().max_queued_bytes, 60);
    }

    #[test]
    fn overflow_evicts_coalesces_drops_and_waits_for_idr() {
        let q = VideoQueue::new(100);
        assert_eq!(
            q.push(chunk(AccessUnitKind::Idr, 0.0, 50)),
            PushResult::Pushed
        );
        assert_eq!(
            q.push(chunk(AccessUnitKind::NonIdr, 0.1, 40)),
            PushResult::Pushed
        );
        // Incoming P exceeds cap: evict queued IDR/P -> coalesced DropAck with
        // latest evicted/incoming ts; awaiting IDR.
        assert_eq!(
            q.push(chunk(AccessUnitKind::NonIdr, 0.2, 40)),
            PushResult::OverflowEvicted
        );
        let s = q.stats();
        assert_eq!(s.queued_bytes, 0);
        assert_eq!(s.pending_items, 2);
        assert_eq!(s.dropped_frames, 3);
        assert_eq!(s.overflow_events, 1);

        // Further P frames drop and coalesce into the trailing DropAck.
        assert_eq!(
            q.push(chunk(AccessUnitKind::NonIdr, 0.3, 10)),
            PushResult::DroppedUntilIdr
        );
        assert_eq!(q.stats().dropped_frames, 4);
        assert_eq!(q.stats().pending_items, 2);

        // A fitting IDR is queued and ends waiting-for-IDR.
        assert_eq!(
            q.push(chunk(AccessUnitKind::Idr, 0.4, 60)),
            PushResult::Pushed
        );
        assert_eq!(q.stats().queued_bytes, 60);
        // Next P is queued normally again.
        assert_eq!(
            q.push(chunk(AccessUnitKind::NonIdr, 0.43, 20)),
            PushResult::Pushed
        );
        assert_eq!(q.stats().queued_bytes, 80);

        let mut drop_acks = Vec::new();
        let mut frames = Vec::new();
        let mut resets = 0;
        while let Some(item) = q.pop(Duration::from_millis(5)) {
            match item {
                VideoQueueItem::DropAck { pts_seconds } => drop_acks.push(pts_seconds),
                VideoQueueItem::Frame(f) => frames.push(f.pts_seconds),
                VideoQueueItem::Reset => resets += 1,
            }
        }
        assert_eq!(resets, 1);
        assert_eq!(drop_acks, vec![0.3]);
        assert_eq!(frames, vec![0.4, 0.43]);
    }

    #[test]
    fn overflow_preserves_config_and_oversized_idr() {
        let q = VideoQueue::new(60);
        assert_eq!(
            q.push(chunk(AccessUnitKind::ConfigOnly, 0.0, 10)),
            PushResult::Pushed
        );
        assert_eq!(
            q.push(chunk(AccessUnitKind::Idr, 0.0, 50)),
            PushResult::Pushed
        );
        // Overflow evicts IDR but retains ConfigOnly; incoming P is dropped.
        assert_eq!(
            q.push(chunk(AccessUnitKind::NonIdr, 0.1, 20)),
            PushResult::OverflowEvicted
        );
        let s = q.stats();
        assert_eq!(s.queued_bytes, 10);
        // Incoming IDR fits with retained config and clears needs_idr.
        assert_eq!(
            q.push(chunk(AccessUnitKind::Idr, 0.2, 40)),
            PushResult::Pushed
        );
        assert_eq!(q.stats().queued_bytes, 50);
        assert_eq!(
            q.push(chunk(AccessUnitKind::NonIdr, 0.23, 5)),
            PushResult::Pushed
        );
        let mut kinds = Vec::new();
        while let Some(item) = q.pop(Duration::from_millis(5)) {
            kinds.push(match item {
                VideoQueueItem::DropAck { .. } => "drop",
                VideoQueueItem::Reset => "reset",
                VideoQueueItem::Frame(f) => match f.info.kind {
                    AccessUnitKind::ConfigOnly => "cfg",
                    AccessUnitKind::Idr => "idr",
                    AccessUnitKind::NonIdr => "p",
                    AccessUnitKind::Other => "other",
                },
            });
        }
        assert_eq!(kinds, vec!["reset", "drop", "cfg", "idr", "p"]);

        // Oversized IDR (len > capacity) is still accepted once as recovery.
        let q2 = VideoQueue::new(10);
        assert_eq!(
            q2.push(chunk(AccessUnitKind::Idr, 1.0, 20)),
            PushResult::OverflowEvicted
        );
        assert_eq!(q2.stats().queued_bytes, 20);
        match q2.pop(Duration::from_millis(5)) {
            Some(VideoQueueItem::Reset) => {}
            other => panic!("expected Reset before oversized IDR, got {other:?}"),
        }
        match q2.pop(Duration::from_millis(5)) {
            Some(VideoQueueItem::Frame(f)) => assert_eq!(f.info.kind, AccessUnitKind::Idr),
            other => panic!("expected IDR frame, got {other:?}"),
        }
    }

    #[test]
    fn receive_mode_suppresses_drop_acks_and_close_wakes() {
        let q = std::sync::Arc::new(VideoQueue::new_with_drop_acks(50, false));
        assert_eq!(
            q.push(chunk(AccessUnitKind::Idr, 0.0, 40)),
            PushResult::Pushed
        );
        assert_eq!(
            q.push(chunk(AccessUnitKind::NonIdr, 0.1, 40)),
            PushResult::OverflowEvicted
        );
        // Overflow always emits a Reset marker so receive-ack mode still
        // resets the decoder before the next IDR.
        assert_eq!(q.stats().pending_items, 1);
        match q.pop(Duration::from_millis(5)) {
            Some(VideoQueueItem::Reset) => {}
            other => panic!("expected Reset marker, got {other:?}"),
        }
        assert_eq!(
            q.push(chunk(AccessUnitKind::NonIdr, 0.2, 10)),
            PushResult::DroppedUntilIdr
        );
        assert_eq!(q.stats().pending_items, 0);
        // Config allowed while waiting for IDR; IDR clears waiting state.
        assert_eq!(
            q.push(chunk(AccessUnitKind::ConfigOnly, 0.2, 20)),
            PushResult::Pushed
        );
        assert_eq!(
            q.push(chunk(AccessUnitKind::Idr, 0.2, 20)),
            PushResult::Pushed
        );
        assert_eq!(
            q.push(chunk(AccessUnitKind::NonIdr, 0.23, 5)),
            PushResult::Pushed
        );
        let mut count = 0;
        while q.pop(Duration::from_millis(5)).is_some() {
            count += 1;
        }
        assert_eq!(count, 3);

        let q2 = std::sync::Arc::clone(&q);
        let handle = std::thread::spawn(move || {
            let start = Instant::now();
            let r = q2.pop(Duration::from_secs(5));
            (r.is_none(), start.elapsed())
        });
        std::thread::sleep(Duration::from_millis(20));
        q.close();
        let (was_none, elapsed) = handle.join().unwrap();
        assert!(was_none);
        assert!(elapsed < Duration::from_secs(1));
        assert_eq!(
            q.push(chunk(AccessUnitKind::Idr, 1.0, 5)),
            PushResult::RejectedClosed
        );
        assert!(q.is_closed());
    }
}
