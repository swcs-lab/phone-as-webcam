//! Opt-in per-frame host-side video latency profiling.
//!
//! A [`FrameTrace`] rides along with each queued/encoded/decoded video frame
//! when `--profile-latency` is enabled. Each worker thread records stage
//! durations into a fixed log-linear histogram local to that thread, and the
//! local aggregate is merged into the run-level [`LatencyProfiler`] once at
//! teardown. Correlation never uses `pts_seconds`: the RX thread assigns a
//! run-unique frame id, and the video worker tags each trace with a stream
//! epoch.
//!
//! Disabled profiling leaves every trace `None`, adds no timestamps on the hot
//! path, and produces an empty [`format_summary_lines`] result.

use std::{
    sync::{
        atomic::{
            AtomicU64,
            Ordering,
        },
        Arc,
        Mutex,
        PoisonError,
    },
    time::{
        Duration,
        Instant,
    },
};

/// Frames carry this trace from RX enqueue through decode and SHM handoff.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameTrace {
    pub id: u64,
    pub epoch: u64,
    pub rx_at: Instant,
    pub enqueued_at: Instant,
    pub dequeued_at: Instant,
    pub decode_started_at: Instant,
    pub decode_done_at: Option<Instant>,
    pub handoff_at: Option<Instant>,
}

impl FrameTrace {
    /// Create a trace at RX enqueue time. The worker overwrites its stage
    /// timestamps (dequeue, decode start, epoch, decode done, handoff) before
    /// they are recorded.
    #[must_use]
    pub fn new(id: u64, rx_at: Instant, enqueued_at: Instant) -> Self {
        Self {
            id,
            epoch: 0,
            rx_at,
            enqueued_at,
            dequeued_at: enqueued_at,
            decode_started_at: enqueued_at,
            decode_done_at: None,
            handoff_at: None,
        }
    }
}

const SMALL_NS: usize = 16;
const SUB_BITS: u32 = 4;
const SUB_BUCKETS: usize = 16;
const FIRST_OCTAVE_BIT: u32 = 4;
const LAST_OCTAVE_BIT: u32 = 47;
/// Number of power-of-two octaves in `FIRST_OCTAVE_BIT..=LAST_OCTAVE_BIT`.
const OCTAVE_COUNT: usize = 44;
const OVERFLOW_BUCKET: usize = SMALL_NS + OCTAVE_COUNT * SUB_BUCKETS; // 720
const BUCKET_COUNT: usize = OVERFLOW_BUCKET + 1; // 721

fn bucket_index(ns: u64) -> usize {
    if ns < u64::try_from(SMALL_NS).unwrap_or(u64::MAX) {
        return usize::try_from(ns).unwrap_or(0); // bounded 0..15
    }
    let bit = ns.ilog2(); // >= 4 for ns >= 16
    if bit > LAST_OCTAVE_BIT {
        return OVERFLOW_BUCKET;
    }
    let shift = bit - SUB_BITS;
    let sub = usize::try_from((ns - (1_u64 << bit)) >> shift).unwrap_or(0); // 0..15
    let octave = usize::try_from(bit - FIRST_OCTAVE_BIT).unwrap_or(0);
    SMALL_NS + octave * SUB_BUCKETS + sub.min(SUB_BUCKETS - 1)
}

fn bucket_representative_ns(idx: usize) -> u64 {
    if idx < SMALL_NS {
        return u64::try_from(idx).unwrap_or(u64::MAX); // exact small values
    }
    if idx >= OVERFLOW_BUCKET {
        return 1_u64 << 48; // saturating lower bound; max_ns is exact
    }
    let rel = idx - SMALL_NS;
    let octave = rel / SUB_BUCKETS;
    let bit = FIRST_OCTAVE_BIT.saturating_add(u32::try_from(octave).unwrap_or(u32::MAX));
    let sub = u32::try_from(rel % SUB_BUCKETS).unwrap_or(0);
    let width = 1_u64 << (bit - SUB_BITS);
    let low = (1_u64 << bit) + u64::from(sub) * width;
    low + width / 2
}

/// Fixed 721-bucket histogram with exact count/sum/max and quantized
/// nearest-rank percentiles.
#[derive(Clone)]
struct LatencyHistogram {
    buckets: [u64; BUCKET_COUNT],
    count: u64,
    sum_ns: u128,
    max_ns: u64,
}

impl LatencyHistogram {
    const fn new() -> Self {
        Self {
            buckets: [0; BUCKET_COUNT],
            count: 0,
            sum_ns: 0,
            max_ns: 0,
        }
    }

    fn record_ns(&mut self, ns: u64) {
        let idx = bucket_index(ns).min(OVERFLOW_BUCKET);
        if let Some(slot) = self.buckets.get_mut(idx) {
            *slot = slot.saturating_add(1);
        }
        self.count = self.count.saturating_add(1);
        self.sum_ns = self.sum_ns.saturating_add(u128::from(ns));
        self.max_ns = self.max_ns.max(ns);
    }

    fn record(&mut self, duration: Duration) {
        let ns = u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX);
        self.record_ns(ns);
    }

    fn merge(&mut self, other: &Self) {
        for (dst, src) in self.buckets.iter_mut().zip(other.buckets.iter()) {
            *dst = dst.saturating_add(*src);
        }
        self.count = self.count.saturating_add(other.count);
        self.sum_ns = self.sum_ns.saturating_add(other.sum_ns);
        self.max_ns = self.max_ns.max(other.max_ns);
    }

    fn percentile_ns(&self, percentile: u64) -> Option<u64> {
        if self.count == 0 {
            return None;
        }
        // Nearest-rank: rank = ceil(p * n / 100), clamped to [1, n].
        let rank = percentile.saturating_mul(self.count).saturating_add(99) / 100;
        let rank = rank.clamp(1, self.count);
        let mut cumulative = 0_u64;
        for (idx, &bucket) in self.buckets.iter().enumerate() {
            cumulative = cumulative.saturating_add(bucket);
            if cumulative >= rank {
                return Some(bucket_representative_ns(idx));
            }
        }
        Some(bucket_representative_ns(OVERFLOW_BUCKET))
    }

    fn mean_ns(&self) -> u64 {
        if self.count == 0 {
            return 0;
        }
        let rounded =
            self.sum_ns.saturating_add(u128::from(self.count / 2)) / u128::from(self.count);
        u64::try_from(rounded).unwrap_or(u64::MAX)
    }

    fn summary(&self) -> Option<StageSummary> {
        if self.count == 0 {
            return None;
        }
        Some(StageSummary {
            count: self.count,
            p50_ns: self.percentile_ns(50).unwrap_or(0),
            p95_ns: self.percentile_ns(95).unwrap_or(0),
            p99_ns: self.percentile_ns(99).unwrap_or(0),
            mean_ns: self.mean_ns(),
            max_ns: self.max_ns,
        })
    }
}

/// Per-stage summary values in integer nanoseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StageSummary {
    pub count: u64,
    pub p50_ns: u64,
    pub p95_ns: u64,
    pub p99_ns: u64,
    pub mean_ns: u64,
    pub max_ns: u64,
}

/// Video pipeline stage keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoStage {
    RxToEnqueue,
    QueueWait,
    WorkerPrep,
    Decode,
    DecodeToHandoff,
    SinkWait,
    Publish,
    RxToDecode,
    RxToPublish,
}

const STAGE_COUNT: usize = 9;

impl VideoStage {
    const ALL: [Self; STAGE_COUNT] = [
        Self::RxToEnqueue,
        Self::QueueWait,
        Self::WorkerPrep,
        Self::Decode,
        Self::DecodeToHandoff,
        Self::SinkWait,
        Self::Publish,
        Self::RxToDecode,
        Self::RxToPublish,
    ];

    const fn index(self) -> usize {
        match self {
            Self::RxToEnqueue => 0,
            Self::QueueWait => 1,
            Self::WorkerPrep => 2,
            Self::Decode => 3,
            Self::DecodeToHandoff => 4,
            Self::SinkWait => 5,
            Self::Publish => 6,
            Self::RxToDecode => 7,
            Self::RxToPublish => 8,
        }
    }

    const fn key(self) -> &'static str {
        match self {
            Self::RxToEnqueue => "rx_to_enqueue",
            Self::QueueWait => "queue_wait",
            Self::WorkerPrep => "worker_prep",
            Self::Decode => "decode",
            Self::DecodeToHandoff => "decode_to_handoff",
            Self::SinkWait => "sink_wait",
            Self::Publish => "publish",
            Self::RxToDecode => "rx_to_decode",
            Self::RxToPublish => "rx_to_publish",
        }
    }
}

/// Per-thread local histogram aggregate (~52 KB for 9 stages).
pub(crate) struct LatencyLocal {
    stages: [LatencyHistogram; STAGE_COUNT],
    epochs_max: u64,
    untraced_outputs: u64,
}

impl LatencyLocal {
    fn new() -> Self {
        Self {
            stages: std::array::from_fn(|_| LatencyHistogram::new()),
            epochs_max: 0,
            untraced_outputs: 0,
        }
    }

    pub(crate) fn record_stage(&mut self, stage: VideoStage, duration: Duration) {
        if let Some(hist) = self.stages.get_mut(stage.index()) {
            hist.record(duration);
        }
    }

    fn record_epoch(&mut self, epoch: u64) {
        self.epochs_max = self.epochs_max.max(epoch);
    }

    fn record_untraced_output(&mut self) {
        self.untraced_outputs = self.untraced_outputs.saturating_add(1);
    }

    fn merge(&mut self, other: &Self) {
        for (dst, src) in self.stages.iter_mut().zip(other.stages.iter()) {
            dst.merge(src);
        }
        self.epochs_max = self.epochs_max.max(other.epochs_max);
        self.untraced_outputs = self.untraced_outputs.saturating_add(other.untraced_outputs);
    }
}

/// Startup time-to-first-frame checkpoints, all relative to connect start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StartupSummary {
    pub connect_to_first_rx_ns: Option<u64>,
    pub handshake_to_first_rx_ns: Option<u64>,
    pub connect_to_first_decode_ns: Option<u64>,
    pub handshake_to_first_decode_ns: Option<u64>,
    pub connect_to_first_publish_ns: Option<u64>,
    pub handshake_to_first_publish_ns: Option<u64>,
}

fn startup_summary(
    handshake_ns: Option<u64>,
    first_rx_ns: Option<u64>,
    first_decode_ns: Option<u64>,
    first_publish_ns: Option<u64>,
) -> StartupSummary {
    let handshake_to = |value: Option<u64>| match (value, handshake_ns) {
        (Some(first), Some(handshake)) => Some(first.saturating_sub(handshake)),
        _ => None,
    };
    StartupSummary {
        connect_to_first_rx_ns: first_rx_ns,
        handshake_to_first_rx_ns: handshake_to(first_rx_ns),
        connect_to_first_decode_ns: first_decode_ns,
        handshake_to_first_decode_ns: handshake_to(first_decode_ns),
        connect_to_first_publish_ns: first_publish_ns,
        handshake_to_first_publish_ns: handshake_to(first_publish_ns),
    }
}

/// Aggregated run-level latency results attached to `RunSummary`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatencySummary {
    /// Decoded output frames with a trace (the `decode` stage population).
    pub frames: u64,
    /// Maximum stream epoch seen among profiled frames (0 when none).
    pub epochs: u64,
    /// Decoded outputs whose decoder metadata had no trace (not misattributed).
    pub untraced_outputs: u64,
    pub startup: StartupSummary,
    stages: [Option<StageSummary>; STAGE_COUNT],
}

impl LatencySummary {
    /// Summary for one stage, or `None` when the stage had no samples.
    #[must_use]
    pub fn stage(&self, stage: VideoStage) -> Option<&StageSummary> {
        self.stages.get(stage.index()).and_then(Option::as_ref)
    }
}

const UNSET_CHECKPOINT: u64 = u64::MAX;

/// Run-level profiler shared by the RX loop, video worker, and sink worker.
pub(crate) struct LatencyProfiler {
    started_at: Instant,
    merged: Mutex<LatencyLocal>,
    handshake_elapsed_ns: AtomicU64,
    first_rx_elapsed_ns: AtomicU64,
    first_decoded_elapsed_ns: AtomicU64,
    first_published_elapsed_ns: AtomicU64,
}

impl LatencyProfiler {
    pub(crate) fn new(started_at: Instant) -> Self {
        Self {
            started_at,
            merged: Mutex::new(LatencyLocal::new()),
            handshake_elapsed_ns: AtomicU64::new(UNSET_CHECKPOINT),
            first_rx_elapsed_ns: AtomicU64::new(UNSET_CHECKPOINT),
            first_decoded_elapsed_ns: AtomicU64::new(UNSET_CHECKPOINT),
            first_published_elapsed_ns: AtomicU64::new(UNSET_CHECKPOINT),
        }
    }

    fn elapsed_ns(&self, at: Instant) -> u64 {
        let ns = at.saturating_duration_since(self.started_at).as_nanos();
        u64::try_from(ns).unwrap_or(u64::MAX)
    }

    fn record_once(cell: &AtomicU64, value: u64) {
        let _ = cell.compare_exchange(
            UNSET_CHECKPOINT,
            value,
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
    }

    pub(crate) fn record_handshake(&self, at: Instant) {
        Self::record_once(&self.handshake_elapsed_ns, self.elapsed_ns(at));
    }

    pub(crate) fn record_first_rx(&self, at: Instant) {
        Self::record_once(&self.first_rx_elapsed_ns, self.elapsed_ns(at));
    }

    pub(crate) fn record_first_decoded(&self, at: Instant) {
        Self::record_once(&self.first_decoded_elapsed_ns, self.elapsed_ns(at));
    }

    pub(crate) fn record_first_published(&self, at: Instant) {
        Self::record_once(&self.first_published_elapsed_ns, self.elapsed_ns(at));
    }

    pub(crate) fn merge_local(&self, local: &LatencyLocal) {
        let mut merged = self.merged.lock().unwrap_or_else(PoisonError::into_inner);
        merged.merge(local);
    }

    pub(crate) fn finish(&self) -> LatencySummary {
        let merged = self.merged.lock().unwrap_or_else(PoisonError::into_inner);
        let stages = std::array::from_fn(|index| {
            merged.stages.get(index).and_then(LatencyHistogram::summary)
        });
        let frames = merged
            .stages
            .get(VideoStage::Decode.index())
            .map_or(0, |hist| hist.count);
        let startup = startup_summary(
            checkpoint(&self.handshake_elapsed_ns),
            checkpoint(&self.first_rx_elapsed_ns),
            checkpoint(&self.first_decoded_elapsed_ns),
            checkpoint(&self.first_published_elapsed_ns),
        );
        LatencySummary {
            frames,
            epochs: merged.epochs_max,
            untraced_outputs: merged.untraced_outputs,
            startup,
            stages,
        }
    }
}

fn checkpoint(cell: &AtomicU64) -> Option<u64> {
    let value = cell.load(Ordering::Relaxed);
    (value != UNSET_CHECKPOINT).then_some(value)
}

/// Per-thread profiler state: a boxed local histogram plus the shared profiler
/// handle. The local aggregate is merged on drop so error/early returns still
/// contribute samples captured before the exit.
pub(crate) struct LatencyThread {
    profiler: Option<Arc<LatencyProfiler>>,
    local: Option<Box<LatencyLocal>>,
    first_decoded_recorded: bool,
    first_published_recorded: bool,
    merged: bool,
}

impl LatencyThread {
    pub(crate) fn new(profiler: Option<Arc<LatencyProfiler>>) -> Self {
        let local = profiler.as_ref().map(|_| Box::new(LatencyLocal::new()));
        Self {
            profiler,
            local,
            first_decoded_recorded: false,
            first_published_recorded: false,
            merged: false,
        }
    }

    pub(crate) fn is_enabled(&self) -> bool {
        self.local.is_some()
    }

    pub(crate) fn local_mut(&mut self) -> Option<&mut LatencyLocal> {
        self.local.as_deref_mut()
    }

    pub(crate) fn record_stage(&mut self, stage: VideoStage, duration: Duration) {
        if let Some(local) = self.local.as_deref_mut() {
            local.record_stage(stage, duration);
        }
    }

    pub(crate) fn record_epoch(&mut self, epoch: u64) {
        if let Some(local) = self.local.as_deref_mut() {
            local.record_epoch(epoch);
        }
    }

    pub(crate) fn record_untraced_output(&mut self) {
        if let Some(local) = self.local.as_deref_mut() {
            local.record_untraced_output();
        }
    }

    pub(crate) fn record_first_decoded(&mut self, at: Instant) {
        if self.first_decoded_recorded {
            return;
        }
        self.first_decoded_recorded = true;
        if let Some(profiler) = self.profiler.as_ref() {
            profiler.record_first_decoded(at);
        }
    }

    pub(crate) fn record_first_published_now(&mut self) {
        if self.first_published_recorded {
            return;
        }
        self.first_published_recorded = true;
        if let Some(profiler) = self.profiler.as_ref() {
            profiler.record_first_published(Instant::now());
        }
    }

    pub(crate) fn merge_now(&mut self) {
        if self.merged {
            return;
        }
        self.merged = true;
        if let (Some(profiler), Some(local)) = (self.profiler.as_ref(), self.local.as_deref()) {
            profiler.merge_local(local);
        }
    }
}

impl Drop for LatencyThread {
    fn drop(&mut self) {
        self.merge_now();
    }
}

fn format_ms(ns: u64) -> String {
    let micros = ns.saturating_add(500) / 1_000;
    format!("{}.{:03}", micros / 1_000, micros % 1_000)
}

fn append_startup(out: &mut String, key: &str, value: Option<u64>) {
    if let Some(ns) = value {
        out.push_str(&format!(" {key}={}", format_ms(ns)));
    }
}

/// Format the `latency:` / `latency_<stage>:` / `latency_startup:` summary
/// lines. Returns an empty string when profiling was disabled.
pub(crate) fn format_summary_lines(latency: Option<&LatencySummary>) -> String {
    let Some(latency) = latency else {
        return String::new();
    };
    let mut out = String::new();
    out.push_str(&format!(
        "latency: enabled=1 frames={} epochs={}\n",
        latency.frames, latency.epochs
    ));
    for stage in VideoStage::ALL {
        let Some(stage_summary) = latency.stage(stage) else {
            continue;
        };
        if stage_summary.count == 0 {
            continue;
        }
        out.push_str(&format!(
            "latency_{}: n={} p50_ms={} p95_ms={} p99_ms={} mean_ms={} max_ms={}\n",
            stage.key(),
            stage_summary.count,
            format_ms(stage_summary.p50_ns),
            format_ms(stage_summary.p95_ns),
            format_ms(stage_summary.p99_ns),
            format_ms(stage_summary.mean_ns),
            format_ms(stage_summary.max_ns),
        ));
    }
    let mut startup = String::from("latency_startup:");
    append_startup(
        &mut startup,
        "connect_to_first_rx_ms",
        latency.startup.connect_to_first_rx_ns,
    );
    append_startup(
        &mut startup,
        "handshake_to_first_rx_ms",
        latency.startup.handshake_to_first_rx_ns,
    );
    append_startup(
        &mut startup,
        "connect_to_first_decode_ms",
        latency.startup.connect_to_first_decode_ns,
    );
    append_startup(
        &mut startup,
        "handshake_to_first_decode_ms",
        latency.startup.handshake_to_first_decode_ns,
    );
    append_startup(
        &mut startup,
        "connect_to_first_publish_ms",
        latency.startup.connect_to_first_publish_ns,
    );
    append_startup(
        &mut startup,
        "handshake_to_first_publish_ms",
        latency.startup.handshake_to_first_publish_ns,
    );
    startup.push('\n');
    out.push_str(&startup);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sum_u64(values: &[u64]) -> u128 {
        values.iter().map(|&value| u128::from(value)).sum()
    }

    #[test]
    fn bucket_index_boundaries_and_monotonic() {
        assert_eq!(bucket_index(0), 0);
        assert_eq!(bucket_index(15), 15);
        assert_eq!(bucket_index(16), 16);
        assert_eq!(bucket_index((1_u64 << 48) - 1), OVERFLOW_BUCKET - 1);
        assert_eq!(bucket_index(1_u64 << 48), OVERFLOW_BUCKET);
        assert_eq!(bucket_index(u64::MAX), OVERFLOW_BUCKET);

        let mut values = vec![0_u64, 1, 15, 16, 17, 31, 32, 33, 1_000, 1_000_000];
        for bit in FIRST_OCTAVE_BIT..=LAST_OCTAVE_BIT {
            let value = 1_u64 << bit;
            values.push(value.saturating_sub(1));
            values.push(value);
            values.push(value.saturating_add(1));
        }
        values.push((1_u64 << 48) - 1);
        values.push(1_u64 << 48);
        values.push(u64::MAX);
        values.sort_unstable();
        values.dedup();
        let mut previous = 0;
        for value in values {
            let idx = bucket_index(value);
            assert!(idx < BUCKET_COUNT, "value {value} -> idx {idx}");
            assert!(
                idx >= previous,
                "bucket index not monotonic at {value}: {previous} -> {idx}"
            );
            previous = idx;
        }
        for bit in FIRST_OCTAVE_BIT..=LAST_OCTAVE_BIT {
            assert!(bucket_index(1_u64 << bit) < OVERFLOW_BUCKET);
        }
        assert_eq!(bucket_representative_ns(0), 0);
        assert_eq!(bucket_representative_ns(15), 15);
        assert_eq!(bucket_representative_ns(OVERFLOW_BUCKET), 1_u64 << 48);
    }

    #[test]
    fn histogram_exact_count_sum_max_and_percentiles() {
        let mut hist = LatencyHistogram::new();
        let values = [1_000_u64, 2_000, 3_000, 4_000, 10_000_000, 100_000_000];
        for &ns in &values {
            hist.record(Duration::from_nanos(ns));
        }
        assert_eq!(hist.count, 6);
        assert_eq!(hist.sum_ns, sum_u64(&values));
        assert_eq!(hist.max_ns, 100_000_000);
        assert_eq!(
            hist.percentile_ns(50),
            Some(bucket_representative_ns(bucket_index(3_000)))
        );
        assert_eq!(
            hist.percentile_ns(95),
            Some(bucket_representative_ns(bucket_index(100_000_000)))
        );
        assert_eq!(
            hist.percentile_ns(99),
            Some(bucket_representative_ns(bucket_index(100_000_000)))
        );

        // n=4, p50 -> nearest rank 2.
        let mut four = LatencyHistogram::new();
        for ns in [1_000_u64, 2_000, 3_000, 4_000] {
            four.record(Duration::from_nanos(ns));
        }
        assert_eq!(four.percentile_ns(50), Some(2_016));
        assert_eq!(
            four.percentile_ns(95),
            Some(bucket_representative_ns(bucket_index(4_000)))
        );
        assert_eq!(
            four.percentile_ns(99),
            Some(bucket_representative_ns(bucket_index(4_000)))
        );

        // Values below 16 ns are exact.
        let mut exact = LatencyHistogram::new();
        for ns in 1..=4_u64 {
            exact.record(Duration::from_nanos(ns));
        }
        assert_eq!(exact.percentile_ns(50), Some(2));
        assert_eq!(exact.percentile_ns(95), Some(4));
        assert_eq!(exact.percentile_ns(99), Some(4));

        // n=100: ranks p50=50, p95=95, p99=99.
        let mut hundred = LatencyHistogram::new();
        for ns in 1..=100_u64 {
            hundred.record(Duration::from_nanos(ns));
        }
        assert_eq!(hundred.count, 100);
        assert_eq!(
            hundred.percentile_ns(50),
            Some(bucket_representative_ns(bucket_index(50)))
        );
        assert_eq!(
            hundred.percentile_ns(95),
            Some(bucket_representative_ns(bucket_index(95)))
        );
        assert_eq!(
            hundred.percentile_ns(99),
            Some(bucket_representative_ns(bucket_index(99)))
        );

        // A single sample returns its own bucket representative for all ranks.
        let mut single = LatencyHistogram::new();
        single.record(Duration::from_nanos(5_000));
        let expected = Some(bucket_representative_ns(bucket_index(5_000)));
        assert_eq!(single.percentile_ns(50), expected);
        assert_eq!(single.percentile_ns(95), expected);
        assert_eq!(single.percentile_ns(99), expected);
        assert_eq!(single.mean_ns(), 5_000);
        assert_eq!(single.max_ns, 5_000);

        let mut equal = LatencyHistogram::new();
        for _ in 0..1_000 {
            equal.record(Duration::from_nanos(5_000));
        }
        assert_eq!(equal.count, 1_000);
        assert_eq!(equal.percentile_ns(50), expected);
        assert_eq!(equal.percentile_ns(95), expected);
        assert_eq!(equal.percentile_ns(99), expected);
        assert_eq!(equal.mean_ns(), 5_000);
        assert_eq!(equal.max_ns, 5_000);

        let empty = LatencyHistogram::new();
        assert_eq!(empty.percentile_ns(50), None);
        assert_eq!(empty.mean_ns(), 0);
        assert!(empty.summary().is_none());
    }

    #[test]
    fn histogram_merge_conserves_statistics_and_handles_overflow() {
        let mut left = LatencyLocal::new();
        let mut right = LatencyLocal::new();
        let left_values = [1_000_u64, 2_000, 5_000];
        let right_values = [4_000_u64, 10_000, 100_000];
        for &ns in &left_values {
            left.record_stage(VideoStage::Decode, Duration::from_nanos(ns));
        }
        for &ns in &right_values {
            right.record_stage(VideoStage::Decode, Duration::from_nanos(ns));
        }
        left.merge(&right);

        let mut single = LatencyHistogram::new();
        for &ns in left_values.iter().chain(right_values.iter()) {
            single.record(Duration::from_nanos(ns));
        }
        let merged = left
            .stages
            .get(VideoStage::Decode.index())
            .expect("decode histogram");
        assert_eq!(merged.count, single.count);
        assert_eq!(merged.sum_ns, single.sum_ns);
        assert_eq!(merged.max_ns, single.max_ns);
        assert_eq!(merged.percentile_ns(50), single.percentile_ns(50));
        assert_eq!(merged.percentile_ns(95), single.percentile_ns(95));
        assert_eq!(merged.percentile_ns(99), single.percentile_ns(99));
        assert_eq!(merged.mean_ns(), single.mean_ns());

        let mut epochs_a = LatencyLocal::new();
        epochs_a.record_epoch(1);
        epochs_a.record_untraced_output();
        let mut epochs_b = LatencyLocal::new();
        epochs_b.record_epoch(3);
        epochs_b.record_untraced_output();
        epochs_a.merge(&epochs_b);
        assert_eq!(epochs_a.epochs_max, 3);
        assert_eq!(epochs_a.untraced_outputs, 2);

        let mut huge = LatencyHistogram::new();
        huge.record(Duration::from_hours(24));
        huge.record(Duration::from_nanos(u64::MAX));
        huge.record(Duration::from_secs(u64::MAX));
        assert_eq!(huge.count, 3);
        assert_eq!(huge.max_ns, u64::MAX);
        assert_eq!(huge.buckets.get(OVERFLOW_BUCKET), Some(&2));
        assert_eq!(
            huge.percentile_ns(50),
            Some(bucket_representative_ns(OVERFLOW_BUCKET))
        );
    }

    #[test]
    fn format_ms_three_decimals() {
        assert_eq!(format_ms(0), "0.000");
        assert_eq!(format_ms(500), "0.001");
        assert_eq!(format_ms(1_000), "0.001");
        assert_eq!(format_ms(999_499), "0.999");
        assert_eq!(format_ms(999_500), "1.000");
        assert_eq!(format_ms(1_000_000), "1.000");
        assert_eq!(format_ms(1_234_567), "1.235");
        assert_eq!(format_ms(1_500_000), "1.500");
        assert_eq!(format_ms(1_000_000_000), "1000.000");
    }

    #[test]
    fn summary_format_only_when_present_and_zero_frames() {
        assert_eq!(format_summary_lines(None), "");

        let zero = LatencySummary {
            frames: 0,
            epochs: 0,
            untraced_outputs: 0,
            startup: StartupSummary::default(),
            stages: [None; STAGE_COUNT],
        };
        assert_eq!(
            format_summary_lines(Some(&zero)),
            "latency: enabled=1 frames=0 epochs=0\nlatency_startup:\n"
        );

        let mut stages = [None; STAGE_COUNT];
        stages[VideoStage::Decode.index()] = Some(StageSummary {
            count: 1,
            p50_ns: 1_234_567,
            p95_ns: 2_000_000,
            p99_ns: 3_000_000,
            mean_ns: 1_500_000,
            max_ns: 4_000_000,
        });
        stages[VideoStage::SinkWait.index()] = Some(StageSummary {
            count: 2,
            p50_ns: 0,
            p95_ns: 1_000,
            p99_ns: 2_000,
            mean_ns: 500,
            max_ns: 2_000,
        });
        let summary = LatencySummary {
            frames: 1,
            epochs: 2,
            untraced_outputs: 0,
            startup: StartupSummary {
                connect_to_first_rx_ns: Some(412_500_000),
                handshake_to_first_rx_ns: Some(180_200_000),
                connect_to_first_decode_ns: Some(465_000_000),
                handshake_to_first_decode_ns: Some(232_700_000),
                connect_to_first_publish_ns: None,
                handshake_to_first_publish_ns: None,
            },
            stages,
        };
        let text = format_summary_lines(Some(&summary));
        let expected = concat!(
            "latency: enabled=1 frames=1 epochs=2\n",
            "latency_decode: n=1 p50_ms=1.235 p95_ms=2.000 p99_ms=3.000 mean_ms=1.500 max_ms=4.000\n",
            "latency_sink_wait: n=2 p50_ms=0.000 p95_ms=0.001 p99_ms=0.002 mean_ms=0.001 max_ms=0.002\n",
            "latency_startup: connect_to_first_rx_ms=412.500 handshake_to_first_rx_ms=180.200 connect_to_first_decode_ms=465.000 handshake_to_first_decode_ms=232.700\n",
        );
        assert_eq!(text, expected);
        assert!(!text.contains("rx_to_enqueue"));
        assert!(!text.contains("connect_to_first_publish_ms"));
    }

    #[test]
    fn profiler_finish_builds_single_sample_stage_and_startup() {
        let started = Instant::now();
        let profiler = LatencyProfiler::new(started);
        let mut local = LatencyLocal::new();
        local.record_stage(VideoStage::Decode, Duration::from_nanos(5_000));
        local.record_epoch(1);
        profiler.merge_local(&local);
        profiler.record_handshake(started + Duration::from_millis(100));
        profiler.record_first_rx(started + Duration::from_millis(250));
        profiler.record_first_decoded(started + Duration::from_millis(300));
        let summary = profiler.finish();
        assert_eq!(summary.frames, 1);
        assert_eq!(summary.epochs, 1);
        let decode = summary.stage(VideoStage::Decode).expect("decode stage");
        assert_eq!(decode.count, 1);
        assert_eq!(decode.p50_ns, bucket_representative_ns(bucket_index(5_000)));
        assert_eq!(decode.p95_ns, decode.p50_ns);
        assert_eq!(decode.p99_ns, decode.p50_ns);
        assert_eq!(decode.mean_ns, 5_000);
        assert_eq!(decode.max_ns, 5_000);
        assert_eq!(summary.startup.connect_to_first_rx_ns, Some(250_000_000));
        assert_eq!(summary.startup.handshake_to_first_rx_ns, Some(150_000_000));
        assert_eq!(
            summary.startup.connect_to_first_decode_ns,
            Some(300_000_000)
        );
        assert_eq!(
            summary.startup.handshake_to_first_decode_ns,
            Some(200_000_000)
        );
        assert_eq!(summary.startup.connect_to_first_publish_ns, None);
        assert!(summary.stage(VideoStage::Publish).is_none());
    }

    #[test]
    fn startup_timings_compute_differences() {
        let startup = startup_summary(Some(100), Some(250), Some(300), Some(400));
        assert_eq!(startup.connect_to_first_rx_ns, Some(250));
        assert_eq!(startup.handshake_to_first_rx_ns, Some(150));
        assert_eq!(startup.connect_to_first_decode_ns, Some(300));
        assert_eq!(startup.handshake_to_first_decode_ns, Some(200));
        assert_eq!(startup.connect_to_first_publish_ns, Some(400));
        assert_eq!(startup.handshake_to_first_publish_ns, Some(300));

        let no_handshake = startup_summary(None, Some(250), Some(300), None);
        assert_eq!(no_handshake.connect_to_first_rx_ns, Some(250));
        assert_eq!(no_handshake.handshake_to_first_rx_ns, None);
        assert_eq!(no_handshake.connect_to_first_decode_ns, Some(300));
        assert_eq!(no_handshake.handshake_to_first_decode_ns, None);
        assert_eq!(no_handshake.connect_to_first_publish_ns, None);
        assert_eq!(no_handshake.handshake_to_first_publish_ns, None);

        assert_eq!(
            startup_summary(None, None, None, None),
            StartupSummary::default()
        );

        // A late handshake saturates to zero instead of panicking.
        let skewed = startup_summary(Some(500), Some(250), None, None);
        assert_eq!(skewed.handshake_to_first_rx_ns, Some(0));
    }
}
