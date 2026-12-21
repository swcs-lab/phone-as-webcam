//! PCM ring buffer, 48 kHz → device-rate resampler, watermark drift control,
//! and bounded playback queue shared between the audio decode worker and the
//! output device callback.
//!
//! Threading model:
//! - One producer (the host audio worker) calls [`PcmQueue::push_samples`] with
//!   decoded 48 kHz mono i16 PCM.
//! - One consumer (e.g. the `cpal` stream callback) calls
//!   [`AudioPipeline::next_sample`] once per output frame and duplicates the
//!   mono sample across device channels in the sink.
//!
//! The queue is lock-free (`crossbeam-queue::ArrayQueue`) and bounded; if the
//! producer outruns the consumer past capacity, the oldest samples are
//! overwritten (never unbounded memory/latency). The consumer applies:
//! - prefill gating (silence until `start_fill_samples` are queued),
//! - linear interpolation from 48 kHz to the output device rate,
//! - soft watermark drift control (up to ±`max_rate_adjust` rate correction),
//! - a hard high-watermark trim (drops the oldest backlog beyond the limit to
//!   recover from long stalls without seconds of latency).

use std::sync::{
    atomic::{
        AtomicU32,
        AtomicU64,
        Ordering,
    },
    Arc,
};

use crossbeam_queue::ArrayQueue;

use crate::error::MediaError;

/// Nominal decoded PCM sample rate (Android Opus stream: 48 kHz mono).
pub const AUDIO_SAMPLE_RATE_HZ: u32 = 48_000;

/// Default queue capacity in input samples (1 second at 48 kHz).
pub const DEFAULT_AUDIO_BUFFER_SAMPLES: usize = 48_000;

/// Maximum software rate adjustment (0.5% ≈ 8.6 cents) used for drift control.
pub const DEFAULT_MAX_RATE_ADJUST: f64 = 0.005;

/// Watermark/drift control configuration for [`AudioPipeline`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DriftConfig {
    /// Target queue fill in input samples (default 2880 = 60 ms at 48 kHz).
    pub target_fill_samples: usize,
    /// Deadband around the target where the resampling rate is left nominal
    /// (default 480 = 10 ms).
    pub deadband_samples: usize,
    /// Queue fill above which the consumer discards the oldest excess samples
    /// down to the target (default 9600 = 200 ms).
    pub hard_high_samples: usize,
    /// Maximum relative rate adjustment (fraction, e.g. 0.005 = ±0.5%).
    pub max_rate_adjust: f64,
    /// How often (in output frames) the drift controller updates its rate.
    pub control_interval_frames: u32,
    /// Sample rate of the incoming PCM stream (normally 48 kHz).
    pub input_rate: u32,
}

impl Default for DriftConfig {
    fn default() -> Self {
        Self {
            target_fill_samples: 2_880,
            deadband_samples: 480,
            hard_high_samples: 9_600,
            max_rate_adjust: DEFAULT_MAX_RATE_ADJUST,
            control_interval_frames: 64,
            input_rate: AUDIO_SAMPLE_RATE_HZ,
        }
    }
}

impl DriftConfig {
    /// Queue fill at which playback starts after prefill silence.
    #[must_use]
    pub const fn start_fill_samples(&self) -> usize {
        let threshold = self
            .target_fill_samples
            .saturating_sub(self.deadband_samples);
        if threshold == 0 {
            1
        } else {
            threshold
        }
    }

    fn validate(&self, output_rate: u32) -> Result<(), MediaError> {
        if self.input_rate == 0 {
            return Err(MediaError::Format(
                "audio input rate must be > 0".to_owned(),
            ));
        }
        if output_rate == 0 {
            return Err(MediaError::Format(
                "audio output rate must be > 0".to_owned(),
            ));
        }
        if self.target_fill_samples == 0 {
            return Err(MediaError::Format(
                "drift target_fill_samples must be > 0".to_owned(),
            ));
        }
        if self.deadband_samples >= self.target_fill_samples {
            return Err(MediaError::Format(
                "drift deadband_samples must be smaller than target_fill_samples".to_owned(),
            ));
        }
        if self.hard_high_samples <= self.target_fill_samples {
            return Err(MediaError::Format(
                "drift hard_high_samples must be greater than target_fill_samples".to_owned(),
            ));
        }
        if !self.max_rate_adjust.is_finite()
            || self.max_rate_adjust < 0.0
            || self.max_rate_adjust > 0.05
        {
            return Err(MediaError::Format(
                "drift max_rate_adjust must be finite and within 0..=0.05".to_owned(),
            ));
        }
        if self.control_interval_frames == 0 {
            return Err(MediaError::Format(
                "drift control_interval_frames must be > 0".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Counters for the bounded PCM queue (shared between producer and consumer).
#[derive(Debug, Default)]
pub struct AudioQueueCounters {
    pushed: AtomicU64,
    dropped_oldest: AtomicU64,
}

impl AudioQueueCounters {
    #[must_use]
    pub fn pushed(&self) -> u64 {
        self.pushed.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn dropped_oldest(&self) -> u64 {
        self.dropped_oldest.load(Ordering::Relaxed)
    }
}

/// Bound, lock-free PCM queue of mono i16 samples. Cloning shares the same
/// underlying queue (producer/consumer handles).
#[derive(Clone)]
pub struct PcmQueue {
    inner: Arc<ArrayQueue<i16>>,
    counters: Arc<AudioQueueCounters>,
}

impl PcmQueue {
    /// Create a queue holding at most `capacity_samples` (minimum 1).
    #[must_use]
    pub fn new(capacity_samples: usize) -> Self {
        let capacity = capacity_samples.max(1);
        Self {
            inner: Arc::new(ArrayQueue::new(capacity)),
            counters: Arc::new(AudioQueueCounters::default()),
        }
    }

    #[must_use]
    pub fn capacity(&self) -> usize {
        self.inner.capacity()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    #[must_use]
    pub fn counters(&self) -> Arc<AudioQueueCounters> {
        Arc::clone(&self.counters)
    }

    /// Push decoded PCM samples. When the queue is full the oldest samples are
    /// overwritten; returns the number of samples dropped that way.
    #[must_use]
    pub fn push_samples(&self, samples: &[i16]) -> u64 {
        let mut dropped = 0u64;
        for &sample in samples {
            if self.inner.force_push(sample).is_some() {
                dropped = dropped.saturating_add(1);
            }
        }
        self.counters
            .pushed
            .fetch_add(samples.len() as u64, Ordering::Relaxed);
        if dropped > 0 {
            self.counters
                .dropped_oldest
                .fetch_add(dropped, Ordering::Relaxed);
        }
        dropped
    }

    /// Pop the oldest sample, if any (consumer side).
    #[must_use]
    pub fn pop(&self) -> Option<i16> {
        self.inner.pop()
    }

    /// Discard up to `count` oldest samples; returns how many were discarded.
    #[must_use]
    pub fn discard(&self, count: usize) -> usize {
        let mut discarded = 0usize;
        while discarded < count {
            if self.pop().is_none() {
                break;
            }
            discarded += 1;
        }
        discarded
    }
}

/// Snapshot of playback pipeline metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AudioPipelineSnapshot {
    /// Total output frames requested via [`AudioPipeline::next_sample`].
    pub total_frames: u64,
    /// Frames carrying real resampled audio.
    pub audio_frames: u64,
    /// Initial silence frames emitted while waiting for prefill.
    pub prefill_frames: u64,
    /// Frames emitted as silence after playback started because input underran.
    pub underrun_frames: u64,
    /// Samples discarded by the hard high-watermark trim.
    pub trimmed_samples: u64,
    /// Number of hard high-watermark trims performed.
    pub hard_trim_events: u64,
    /// Total input samples pushed to the queue.
    pub queue_pushed: u64,
    /// Input samples overwritten in the queue due to capacity overflow.
    pub queue_dropped: u64,
    /// Recent output peak amplitude (`0..=32768`), decaying to zero in silence.
    pub peak_sample: u16,
}

/// Shared metrics updated by [`AudioPipeline`].
#[derive(Debug, Default)]
struct PipelineAtomics {
    total_frames: AtomicU64,
    audio_frames: AtomicU64,
    prefill_frames: AtomicU64,
    underrun_frames: AtomicU64,
    trimmed_samples: AtomicU64,
    hard_trim_events: AtomicU64,
    peak_sample: AtomicU32,
}

/// Cloneable monitor for a playback pipeline's live counters.
#[derive(Clone)]
pub struct AudioPipelineMonitor {
    atomics: Arc<PipelineAtomics>,
    queue: Arc<AudioQueueCounters>,
}

impl AudioPipelineMonitor {
    #[must_use]
    pub fn snapshot(&self) -> AudioPipelineSnapshot {
        AudioPipelineSnapshot {
            total_frames: self.atomics.total_frames.load(Ordering::Relaxed),
            audio_frames: self.atomics.audio_frames.load(Ordering::Relaxed),
            prefill_frames: self.atomics.prefill_frames.load(Ordering::Relaxed),
            underrun_frames: self.atomics.underrun_frames.load(Ordering::Relaxed),
            trimmed_samples: self.atomics.trimmed_samples.load(Ordering::Relaxed),
            hard_trim_events: self.atomics.hard_trim_events.load(Ordering::Relaxed),
            queue_pushed: self.queue.pushed(),
            queue_dropped: self.queue.dropped_oldest(),
            peak_sample: u16::try_from(self.atomics.peak_sample.load(Ordering::Relaxed) >> 8)
                .unwrap_or(u16::MAX),
        }
    }
}

/// Pure soft drift adjustment for a given queue fill in input samples.
///
/// Returns a relative rate factor in `[-max_rate_adjust, +max_rate_adjust]`:
/// positive when the queue is above target (consume input faster), negative
/// when below target (consume input slower to rebuild buffered latency).
#[must_use]
pub fn drift_adjustment(fill_samples: usize, config: &DriftConfig) -> f64 {
    // Sample counts are bounded by queue/watermark sizes well below u32::MAX.
    let to_f64 = |samples: usize| f64::from(u32::try_from(samples).unwrap_or(u32::MAX));
    let target = to_f64(config.target_fill_samples);
    if target <= 0.0 {
        return 0.0;
    }
    let deadband = to_f64(config.deadband_samples);
    let error = to_f64(fill_samples) - target;
    let excess = if error > deadband {
        error - deadband
    } else if error < -deadband {
        error + deadband
    } else {
        0.0
    };
    if excess == 0.0 || config.max_rate_adjust == 0.0 {
        return 0.0;
    }
    (excess / target).clamp(-1.0, 1.0) * config.max_rate_adjust
}

/// Linear-interpolating resampler from input samples to output frames.
///
/// `step` is input samples consumed per output frame (`input_rate /
/// output_rate`, possibly adjusted slightly for clock-drift control). The
/// resampler keeps its fractional phase and previous/lookahead samples across
/// calls so a device callback chunk boundary does not create discontinuities.
struct LinearResampler {
    started: bool,
    prev: i16,
    next: Option<i16>,
    frac: f64,
}

impl LinearResampler {
    const fn new() -> Self {
        Self {
            started: false,
            prev: 0,
            next: None,
            frac: 0.0,
        }
    }

    fn reset(&mut self) {
        self.started = false;
        self.prev = 0;
        self.next = None;
        self.frac = 0.0;
    }

    /// Produce one output sample at the current fractional position, then
    /// advance the phase by `step`. Returns `None` when input is missing
    /// (underrun); phase is left unchanged so the next call resumes cleanly.
    #[allow(clippy::cast_possible_truncation)] // rounded and clamped to i16 range
    fn next_sample(&mut self, queue: &PcmQueue, step: f64) -> Option<i16> {
        if !self.started {
            let first = queue.pop()?;
            self.prev = first;
            self.started = true;
            self.frac = 0.0;
        }
        while self.frac >= 1.0 {
            let next = self.next.take().or_else(|| queue.pop())?;
            self.prev = next;
            self.frac -= 1.0;
        }
        let sample = if self.frac <= 0.0 {
            self.prev
        } else {
            if self.next.is_none() {
                self.next = queue.pop();
            }
            let next = self.next?;
            let a = f64::from(self.prev);
            let b = f64::from(next);
            let value = (a + (b - a) * self.frac).round();
            value.clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16
        };
        self.frac += step;
        Some(sample)
    }
}

/// Resampling + drift-controlled playback pipeline consuming a [`PcmQueue`].
pub struct AudioPipeline {
    queue: PcmQueue,
    resampler: LinearResampler,
    config: DriftConfig,
    nominal_step: f64,
    current_adjust: f64,
    control_countdown: u32,
    started: bool,
    atomics: Arc<PipelineAtomics>,
}

impl AudioPipeline {
    /// Create a playback pipeline for `output_rate` Hz. Returns the pipeline
    /// and a cloneable monitor for counters. The queue is shared with the
    /// producer side; cloning `queue` before passing it in is recommended.
    pub fn new(
        queue: PcmQueue,
        output_rate: u32,
        config: DriftConfig,
    ) -> Result<(Self, AudioPipelineMonitor), MediaError> {
        config.validate(output_rate)?;
        let capacity = queue.capacity();
        let start_fill = config.start_fill_samples();
        if capacity < start_fill {
            return Err(MediaError::Format(format!(
                "PCM queue capacity {capacity} is smaller than start_fill_samples {start_fill}"
            )));
        }
        let nominal_step = f64::from(config.input_rate) / f64::from(output_rate);
        if !nominal_step.is_finite() || nominal_step <= 0.0 {
            return Err(MediaError::Format("invalid resampler step".to_owned()));
        }
        let atomics = Arc::new(PipelineAtomics::default());
        let monitor = AudioPipelineMonitor {
            atomics: Arc::clone(&atomics),
            queue: queue.counters(),
        };
        Ok((
            Self {
                queue,
                resampler: LinearResampler::new(),
                config,
                nominal_step,
                current_adjust: 0.0,
                control_countdown: 0,
                started: false,
                atomics,
            },
            monitor,
        ))
    }

    /// Current soft drift rate adjustment (fraction; 0.0 = nominal).
    #[must_use]
    pub fn current_adjust(&self) -> f64 {
        self.current_adjust
    }

    /// Reset playback state (used if the audio stream is restarted/format
    /// changes). Queued samples are retained in the queue.
    pub fn reset(&mut self) {
        self.resampler.reset();
        self.started = false;
        self.current_adjust = 0.0;
        self.control_countdown = 0;
        self.atomics.peak_sample.store(0, Ordering::Relaxed);
    }

    /// Track a decaying peak envelope for level meters. Values are stored with
    /// eight fractional bits so the exponential release (>> 15 per output
    /// frame, roughly a 0.7 s time constant at 48 kHz) decays quiet speech at
    /// the same rate as loud audio and still reaches zero in silence.
    fn track_peak(&self, sample: i16) {
        let fixed = u32::from(sample.unsigned_abs()) << 8;
        let previous = self.atomics.peak_sample.load(Ordering::Relaxed);
        let decay = (previous >> 15).max(1);
        let decayed = previous.saturating_sub(decay);
        self.atomics
            .peak_sample
            .store(decayed.max(fixed), Ordering::Relaxed);
    }

    fn update_control(&mut self) {
        let fill = self.queue.len();
        if fill > self.config.hard_high_samples {
            let drop = fill - self.config.target_fill_samples;
            let discarded = self.queue.discard(drop);
            self.atomics
                .trimmed_samples
                .fetch_add(discarded as u64, Ordering::Relaxed);
            self.atomics
                .hard_trim_events
                .fetch_add(1, Ordering::Relaxed);
        }
        let fill_after = self.queue.len();
        self.current_adjust = drift_adjustment(fill_after, &self.config);
        // The current call already performed a control update; schedule the
        // next one after `control_interval_frames` calls in total.
        self.control_countdown = self.config.control_interval_frames.saturating_sub(1);
    }

    /// Produce one mono output sample at the configured output rate.
    ///
    /// Returns `0` during initial prefill or on underrun (silence). Call once
    /// per output frame (not per interleaved channel sample).
    #[must_use]
    pub fn next_sample(&mut self) -> i16 {
        self.atomics.total_frames.fetch_add(1, Ordering::Relaxed);
        if !self.started {
            if self.queue.len() >= self.config.start_fill_samples() {
                self.started = true;
            } else {
                self.atomics.prefill_frames.fetch_add(1, Ordering::Relaxed);
                self.track_peak(0);
                return 0;
            }
        }
        if self.control_countdown == 0 {
            self.update_control();
        } else {
            self.control_countdown -= 1;
        }
        let step = self.nominal_step * (1.0 + self.current_adjust);
        if let Some(sample) = self.resampler.next_sample(&self.queue, step) {
            self.atomics.audio_frames.fetch_add(1, Ordering::Relaxed);
            self.track_peak(sample);
            sample
        } else {
            self.atomics.underrun_frames.fetch_add(1, Ordering::Relaxed);
            self.track_peak(0);
            0
        }
    }

    /// Fill `out` with mono output samples (one per frame).
    pub fn render_mono_i16(&mut self, out: &mut [i16]) {
        for sample in out {
            *sample = self.next_sample();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config() -> DriftConfig {
        DriftConfig {
            target_fill_samples: 960,
            deadband_samples: 0,
            hard_high_samples: 100_000,
            max_rate_adjust: 0.0,
            control_interval_frames: 64,
            input_rate: 48_000,
        }
    }

    #[test]
    fn pcm_queue_is_bounded_and_overwrites_oldest() {
        let queue = PcmQueue::new(4);
        assert_eq!(queue.capacity(), 4);
        assert_eq!(queue.push_samples(&[1, 2, 3]), 0);
        assert_eq!(queue.len(), 3);
        assert_eq!(queue.push_samples(&[4, 5, 6]), 2);
        assert_eq!(queue.len(), 4);
        assert_eq!(queue.counters().pushed(), 6);
        assert_eq!(queue.counters().dropped_oldest(), 2);
        assert_eq!(queue.pop(), Some(3));
        assert_eq!(queue.pop(), Some(4));
        assert_eq!(queue.pop(), Some(5));
        assert_eq!(queue.pop(), Some(6));
        assert_eq!(queue.pop(), None);
        // Capacity minimum is 1.
        let tiny = PcmQueue::new(0);
        assert_eq!(tiny.capacity(), 1);
        assert_eq!(tiny.discard(3), 0);
    }

    #[test]
    fn linear_resampler_identity_upsample_and_downsample() {
        let queue = PcmQueue::new(16);
        let mut r = LinearResampler::new();
        let _ = queue.push_samples(&[0, 1000, -1000, 2000]);
        let out: Vec<i16> = std::iter::from_fn(|| r.next_sample(&queue, 1.0)).collect();
        assert_eq!(out, vec![0, 1000, -1000, 2000]);

        let mut r = LinearResampler::new();
        let _ = queue.push_samples(&[0, 1000, 2000]);
        let out: Vec<i16> = std::iter::from_fn(|| r.next_sample(&queue, 0.5)).collect();
        assert_eq!(out, vec![0, 500, 1000, 1500, 2000]);

        let mut r = LinearResampler::new();
        let _ = queue.push_samples(&[0, 1000, 2000, 3000, 4000]);
        let out: Vec<i16> = std::iter::from_fn(|| r.next_sample(&queue, 2.0)).collect();
        assert_eq!(out, vec![0, 2000, 4000]);
    }

    #[test]
    fn resampler_holds_phase_across_underrun_and_resume() {
        let queue = PcmQueue::new(16);
        let mut r = LinearResampler::new();
        let _ = queue.push_samples(&[0, 1000]);
        assert_eq!(r.next_sample(&queue, 0.5), Some(0)); // frac -> 0.5
        assert_eq!(r.next_sample(&queue, 0.5), Some(500)); // frac -> 1.0
        assert_eq!(r.next_sample(&queue, 0.5), Some(1000)); // shift, frac -> 0.5
                                                            // Lookahead missing: underrun without advancing phase.
        assert_eq!(r.next_sample(&queue, 0.5), None);
        let _ = queue.push_samples(&[2000]);
        assert_eq!(r.next_sample(&queue, 0.5), Some(1500));
    }

    #[test]
    fn drift_adjustment_has_deadband_clamp_and_sign() {
        let cfg = DriftConfig {
            target_fill_samples: 2000,
            deadband_samples: 200,
            hard_high_samples: 8000,
            max_rate_adjust: 0.01,
            control_interval_frames: 64,
            input_rate: 48_000,
        };
        assert_eq!(drift_adjustment(2000, &cfg), 0.0);
        assert_eq!(drift_adjustment(2200, &cfg), 0.0);
        assert_eq!(drift_adjustment(1800, &cfg), 0.0);
        // Excess 1000 over target => ratio 0.5 => +0.005.
        assert!((drift_adjustment(3200, &cfg) - 0.005).abs() < 1e-12);
        // Below target excess -1000 => -0.005.
        assert!((drift_adjustment(800, &cfg) + 0.005).abs() < 1e-12);
        // Clamped toward the limits for far-off fills: at fill 0 the excess is
        // -(target - deadband) => -0.9 * max_rate_adjust; high fills clamp at
        // +max_rate_adjust.
        assert!((drift_adjustment(0, &cfg) + 0.009).abs() < 1e-12);
        assert_eq!(drift_adjustment(50_000, &cfg), 0.01);
        // Zero max adjustment disables drift correction.
        let mut off = cfg;
        off.max_rate_adjust = 0.0;
        assert_eq!(drift_adjustment(50_000, &off), 0.0);
    }

    #[test]
    fn pipeline_prefills_and_underran_metrics() {
        let queue = PcmQueue::new(4800);
        let (mut pipeline, monitor) =
            AudioPipeline::new(queue.clone(), 48_000, test_config()).unwrap();
        let _ = queue.push_samples(&[10, 20, 30]);
        // Start threshold is target 960; output stays silent during prefill.
        assert_eq!(pipeline.next_sample(), 0);
        let snap = monitor.snapshot();
        assert_eq!(snap.prefill_frames, 1);
        assert_eq!(snap.audio_frames, 0);
        assert_eq!(snap.underrun_frames, 0);
        assert_eq!(snap.queue_pushed, 3);

        // Fill to target; pipeline starts and emits exact samples at nominal step.
        let mut rest = vec![0i16; 957];
        for (i, s) in rest.iter_mut().enumerate() {
            *s = i16::try_from(40 + i).unwrap();
        }
        let _ = queue.push_samples(&rest);
        let mut out = vec![0i16; 962];
        pipeline.render_mono_i16(&mut out);
        assert_eq!(out[0], 10);
        assert_eq!(out[1], 20);
        assert_eq!(out[2], 30);
        assert_eq!(out[3], 40);
        // 960 samples total in queue: out[959] is the last pushed value 996.
        assert_eq!(out[959], 996);
        // Remaining two outputs underran to silence after input was drained.
        assert_eq!(out[960], 0);
        assert_eq!(out[961], 0);
        let snap = monitor.snapshot();
        assert_eq!(snap.total_frames, 963);
        assert_eq!(snap.prefill_frames, 1);
        assert_eq!(snap.audio_frames, 960);
        assert_eq!(snap.underrun_frames, 2);
        // Peak tracks the loudest rendered sample (~996) and decays after the
        // two underrun frames.
        assert!((900..=996).contains(&snap.peak_sample), "{snap:?}");
        let before = snap.peak_sample;
        for _ in 0..100 {
            assert_eq!(pipeline.next_sample(), 0);
        }
        let decayed = monitor.snapshot().peak_sample;
        assert!(
            decayed < before,
            "peak did not decay: {before} -> {decayed}"
        );
        assert!(decayed > 0, "release should be gradual, got {decayed}");
    }

    #[test]
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    fn pipeline_resamples_48k_to_44k1_and_preserves_tone() {
        let queue = PcmQueue::new(60_000);
        let config = DriftConfig {
            target_fill_samples: 960,
            deadband_samples: 0,
            hard_high_samples: 200_000,
            max_rate_adjust: 0.0,
            control_interval_frames: 64,
            input_rate: 48_000,
        };
        let (mut pipeline, monitor) = AudioPipeline::new(queue.clone(), 44_100, config).unwrap();
        let tone: Vec<i16> = (0..48_000)
            .map(|i| {
                let t = f64::from(i) / 48_000.0;
                (10_000.0 * (2.0 * std::f64::consts::PI * 480.0 * t).sin()) as i16
            })
            .collect();
        let _ = queue.push_samples(&tone);
        let mut out = Vec::new();
        // Render until underrun silence starts appearing after playback.
        loop {
            let sample = pipeline.next_sample();
            if sample == 0 && monitor.snapshot().underrun_frames > 0 {
                break;
            }
            out.push(sample);
        }
        let snap = monitor.snapshot();
        // ~48k input samples at step 48000/44100 produce ~44.1k output frames.
        assert!(
            (44_090..=44_110).contains(&snap.audio_frames),
            "audio_frames={}",
            snap.audio_frames
        );
        assert_eq!(u64::try_from(out.len()).unwrap(), snap.audio_frames);
        assert_eq!(snap.underrun_frames, 1);
        // Count zero crossings of the 480 Hz tone in ~1 second at 44.1 kHz.
        let crossings = out
            .windows(2)
            .filter(|w| (w[0] < 0 && w[1] >= 0) || (w[0] >= 0 && w[1] < 0))
            .count();
        assert!((940..=980).contains(&crossings), "crossings={crossings}");
        // Peak amplitude should remain near the original 10000 (linear interp).
        let peak = out.iter().map(|s| i32::from(*s).abs()).max().unwrap();
        assert!((9_500..=10_100).contains(&peak), "peak={peak}");
    }

    #[test]
    fn pipeline_trims_hard_high_backlog_and_applies_soft_adjustment() {
        let queue = PcmQueue::new(8000);
        let config = DriftConfig {
            target_fill_samples: 1000,
            deadband_samples: 100,
            hard_high_samples: 2000,
            max_rate_adjust: 0.01,
            control_interval_frames: 1,
            input_rate: 48_000,
        };
        let (mut pipeline, monitor) = AudioPipeline::new(queue.clone(), 48_000, config).unwrap();
        // Fill below hard high but above target+deadband: soft positive adjust.
        let samples: Vec<i16> = (0..1500).map(|_| 7).collect();
        let _ = queue.push_samples(&samples);
        assert_eq!(pipeline.next_sample(), 7);
        assert!(pipeline.current_adjust() > 0.0);
        assert_eq!(monitor.snapshot().trimmed_samples, 0);

        // Push far above hard high watermark; next control tick trims to target.
        let _ = queue.push_samples(&vec![9i16; 4000]);
        // Control interval is 1, so next sample triggers trim before rendering.
        let _ = pipeline.next_sample();
        let snap = monitor.snapshot();
        assert_eq!(snap.hard_trim_events, 1);
        assert!(
            snap.trimmed_samples >= 2500,
            "trimmed={}",
            snap.trimmed_samples
        );
        assert!(queue.len() <= 1100, "len={}", queue.len());
        // Queue is now near target => adjustment returns to ~0.
        assert!(pipeline.current_adjust().abs() < 0.01);
    }

    #[test]
    fn pipeline_rejects_queue_smaller_than_start_fill() {
        let default = DriftConfig::default();
        assert_eq!(default.start_fill_samples(), 2_400);
        // Default target 2880 - deadband 480 = 2400 start threshold.
        let small = PcmQueue::new(1024);
        assert!(AudioPipeline::new(small, 48_000, default).is_err());
        let exact = PcmQueue::new(default.start_fill_samples());
        assert!(AudioPipeline::new(exact, 48_000, default).is_ok());
    }

    #[test]
    fn reset_returns_to_prefill_and_negative_adjustment_allows_refill() {
        let queue = PcmQueue::new(4800);
        let (mut pipeline, monitor) =
            AudioPipeline::new(queue.clone(), 48_000, test_config()).unwrap();
        // Fill 5 samples (< start threshold 960): prefill silence.
        let _ = queue.push_samples(&[1, 2, 3, 4, 5]);
        assert_eq!(pipeline.next_sample(), 0);
        assert_eq!(monitor.snapshot().prefill_frames, 1);
        // Fill to threshold, render a few samples, then reset.
        let _ = queue.push_samples(&[6; 955]);
        let mut out = [0i16; 10];
        pipeline.render_mono_i16(&mut out);
        assert_eq!(out[0], 1);
        assert_eq!(out[5], 6);
        assert_eq!(out[9], 6);
        pipeline.reset();
        assert_eq!(pipeline.current_adjust(), 0.0);
        // Queue now holds 950 samples (< 960): reset pipeline prefills again.
        assert_eq!(pipeline.next_sample(), 0);
        assert_eq!(monitor.snapshot().prefill_frames, 2);

        // Negative adjustment when started and fill is below target-deadband.
        let queue = PcmQueue::new(8000);
        let cfg = DriftConfig {
            target_fill_samples: 1000,
            deadband_samples: 100,
            hard_high_samples: 5000,
            max_rate_adjust: 0.01,
            control_interval_frames: 1,
            input_rate: 48_000,
        };
        let (mut pipeline, _monitor) = AudioPipeline::new(queue.clone(), 48_000, cfg).unwrap();
        let samples: Vec<i16> = vec![3; 1200];
        let _ = queue.push_samples(&samples);
        assert_eq!(pipeline.next_sample(), 3);
        assert!(pipeline.current_adjust() > 0.0);
        // Drain until queue fill falls below target - deadband (900).
        for _ in 0..700 {
            let _ = pipeline.next_sample();
        }
        assert!(queue.len() < 900, "len={}", queue.len());
        assert!(
            pipeline.current_adjust() < 0.0,
            "adjust={}",
            pipeline.current_adjust()
        );
    }

    #[test]
    fn concurrent_push_and_render_keep_counters_consistent() {
        let queue = PcmQueue::new(4800); // 100 ms capacity
                                         // Prefill to the start threshold so playback starts deterministically
                                         // before the producer thread runs.
        let _ = queue.push_samples(&[7i16; 2_400]);
        let producer_queue = queue.clone();
        let producer = std::thread::spawn(move || {
            let chunk = [123i16; 960];
            for _ in 0..80 {
                let _ = producer_queue.push_samples(&chunk);
                std::thread::yield_now();
            }
        });
        let (mut pipeline, monitor) =
            AudioPipeline::new(queue.clone(), 48_000, DriftConfig::default()).unwrap();
        // Render 40_000 output frames (~833 ms) while the producer pushes
        // 76_800 input samples; queue stays bounded and nonblocking.
        let mut out = [0i16; 256];
        let mut rendered = 0u64;
        while rendered < 40_000 {
            pipeline.render_mono_i16(&mut out);
            rendered += u64::try_from(out.len()).unwrap();
            assert!(queue.len() <= queue.capacity());
        }
        producer.join().unwrap();
        let snap = monitor.snapshot();
        assert_eq!(snap.total_frames, rendered);
        assert_eq!(
            snap.audio_frames + snap.prefill_frames + snap.underrun_frames,
            snap.total_frames
        );
        assert_eq!(snap.queue_pushed, 2_400 + 80 * 960);
        assert!(snap.queue_dropped <= snap.queue_pushed);
        assert!(snap.audio_frames > 0);
    }

    #[test]
    fn invalid_drift_configs_and_rates_are_rejected() {
        let q = PcmQueue::new(100);
        assert!(AudioPipeline::new(q.clone(), 0, DriftConfig::default()).is_err());
        let default = DriftConfig::default();
        let bad = DriftConfig {
            target_fill_samples: 0,
            ..default
        };
        assert!(AudioPipeline::new(q.clone(), 48_000, bad).is_err());
        let bad = DriftConfig {
            deadband_samples: default.target_fill_samples,
            ..default
        };
        assert!(AudioPipeline::new(q.clone(), 48_000, bad).is_err());
        let bad = DriftConfig {
            hard_high_samples: default.target_fill_samples,
            ..default
        };
        assert!(AudioPipeline::new(q.clone(), 48_000, bad).is_err());
        let bad = DriftConfig {
            max_rate_adjust: f64::NAN,
            ..default
        };
        assert!(AudioPipeline::new(q.clone(), 48_000, bad).is_err());
        let bad = DriftConfig {
            control_interval_frames: 0,
            ..default
        };
        assert!(AudioPipeline::new(q.clone(), 48_000, bad).is_err());
        let bad = DriftConfig {
            input_rate: 0,
            ..default
        };
        assert!(AudioPipeline::new(q, 48_000, bad).is_err());
    }
}
