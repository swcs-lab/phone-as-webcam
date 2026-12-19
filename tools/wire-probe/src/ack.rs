//! `0x09` timing-ack bookkeeping for the receive-time ack policy.
//!
//! The probe has no decoder or renderer, so its receive-time ack carries:
//!
//! - `echo_ts`: the incoming `0x08` frame's `pts_seconds`.
//! - `interval`: seconds since the previous `0x09` was sent (`0.0` on the
//!   first ack).
//! - `render_duration`: `0.0` (no rendering happens in the probe).

use std::time::Duration;

use phone_as_webcam_proto::TimingAck;

/// Tracks ack statistics for a session that sends `0x09` on receive.
#[derive(Debug, Clone, Default)]
pub struct AckTracker {
    last_send: Option<Duration>,
    last_interval: f32,
    last_render: f32,
    sent: u64,
    video_seen: u64,
}

impl AckTracker {
    /// Create a fresh tracker with zeroed timing statistics.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Prepare the `0x09` ack for a video frame observed at monotonic time
    /// `now`, without mutating the last-sent timing state. Call
    /// [`AckTracker::record_sent`] once the frame was actually written to the
    /// socket, so a failed write never affects later intervals or `sent`.
    ///
    /// The returned ack echoes `echo_ts` and carries the elapsed time since
    /// the previous successfully sent ack (`0.0` before the first send) plus a
    /// `0.0` render duration.
    pub fn prepare_ack(&mut self, echo_ts: f32, now: Duration) -> TimingAck {
        self.video_seen += 1;
        let interval = match self.last_send {
            Some(previous) => now.saturating_sub(previous).as_secs_f32(),
            None => 0.0,
        };
        TimingAck::new(echo_ts, interval, 0.0)
    }

    /// Commit a prepared `0x09` ack after it was successfully written to the
    /// socket at monotonic time `sent_at`.
    pub fn record_sent(&mut self, sent_at: Duration, interval: f32) {
        self.last_send = Some(sent_at);
        self.last_interval = interval;
        self.last_render = 0.0;
        self.sent += 1;
    }

    /// Record a video frame that was not acked (for example `--no-ack`, a
    /// frame whose payload failed typed decoding, or a frame handled after the
    /// session deadline).
    pub fn on_video_without_ack(&mut self) {
        self.video_seen += 1;
    }

    /// Number of `0x09` acks successfully handed to the socket so far.
    #[must_use]
    pub const fn sent(&self) -> u64 {
        self.sent
    }

    /// Number of `0x08` video frames observed (acked or not).
    #[must_use]
    pub const fn video_seen(&self) -> u64 {
        self.video_seen
    }

    /// Most recently computed send-to-send interval in seconds.
    #[must_use]
    pub const fn last_interval(&self) -> f32 {
        self.last_interval
    }

    /// Most recently computed render duration in seconds (always 0.0 here).
    #[must_use]
    pub const fn last_render(&self) -> f32 {
        self.last_render
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < 1e-5,
            "expected {expected}, got {actual}"
        );
    }

    fn ack_and_record(tracker: &mut AckTracker, echo_ts: f32, now: Duration) -> TimingAck {
        let ack = tracker.prepare_ack(echo_ts, now);
        tracker.record_sent(now, ack.interval);
        ack
    }

    #[test]
    fn new_tracker_is_zeroed() {
        let tracker = AckTracker::new();
        assert_eq!(tracker.sent(), 0);
        assert_eq!(tracker.video_seen(), 0);
        assert_eq!(tracker.last_interval(), 0.0);
        assert_eq!(tracker.last_render(), 0.0);
    }

    #[test]
    fn acks_echo_current_pts_and_measure_send_to_send_interval() {
        let mut tracker = AckTracker::new();
        let first = ack_and_record(&mut tracker, 1.5, Duration::from_millis(100));
        assert_eq!(first.echo_ts, 1.5);
        assert_eq!(first.interval, 0.0);
        assert_eq!(first.render_duration, 0.0);
        assert_eq!(tracker.sent(), 1);
        assert_eq!(tracker.video_seen(), 1);
        approx(tracker.last_interval(), 0.0);

        let second = ack_and_record(&mut tracker, 1.533, Duration::from_millis(133));
        assert_eq!(second.echo_ts, 1.533);
        approx(second.interval, 0.033);
        assert_eq!(second.render_duration, 0.0);
        assert_eq!(tracker.sent(), 2);
        approx(tracker.last_interval(), 0.033);

        let third = ack_and_record(&mut tracker, 1.566, Duration::from_millis(166));
        assert_eq!(third.echo_ts, 1.566);
        approx(third.interval, 0.033);
        assert_eq!(third.render_duration, 0.0);
        approx(tracker.last_interval(), 0.033);
    }

    #[test]
    fn interval_tracks_non_uniform_gaps() {
        let mut tracker = AckTracker::new();
        let first = ack_and_record(&mut tracker, 0.0, Duration::from_millis(500));
        assert_eq!(first.interval, 0.0);
        let second = ack_and_record(&mut tracker, 1.0, Duration::from_millis(540));
        approx(second.interval, 0.040);
        let third = ack_and_record(&mut tracker, 2.0, Duration::from_millis(615));
        approx(third.interval, 0.075);
        approx(tracker.last_interval(), 0.075);
    }

    #[test]
    fn sent_and_timing_state_commit_only_after_record_sent() {
        let mut tracker = AckTracker::new();
        let ack = tracker.prepare_ack(2.0, Duration::from_millis(10));
        assert_eq!(ack.interval, 0.0);
        assert_eq!(tracker.video_seen(), 1);
        assert_eq!(tracker.sent(), 0, "not sent until record_sent");
        approx(tracker.last_interval(), 0.0);
        tracker.record_sent(Duration::from_millis(10), ack.interval);
        assert_eq!(tracker.sent(), 1);

        let second = tracker.prepare_ack(2.1, Duration::from_millis(60));
        approx(second.interval, 0.050);
        assert_eq!(tracker.sent(), 1, "still not sent until record_sent");
        assert!(
            (tracker.last_interval() - 0.0).abs() < 1e-5,
            "last_interval must not advance before the ack is sent"
        );
        tracker.record_sent(Duration::from_millis(60), second.interval);
        assert_eq!(tracker.sent(), 2);
        approx(tracker.last_interval(), 0.050);
    }

    #[test]
    fn unacked_frames_still_count_as_seen() {
        let mut tracker = AckTracker::new();
        tracker.on_video_without_ack();
        tracker.on_video_without_ack();
        assert_eq!(tracker.video_seen(), 2);
        assert_eq!(tracker.sent(), 0);
        let ack = ack_and_record(&mut tracker, 7.25, Duration::from_millis(50));
        assert_eq!(ack.echo_ts, 7.25);
        assert_eq!(ack.interval, 0.0);
        assert_eq!(tracker.video_seen(), 3);
        assert_eq!(tracker.sent(), 1);
    }

    #[test]
    fn ack_encodes_as_canonical_0x09_frame() {
        let mut tracker = AckTracker::new();
        let ack = ack_and_record(&mut tracker, 3.5, Duration::from_millis(10));
        let frame = ack.to_frame().expect("ack encodes");
        assert_eq!(frame.msg_type, 0x09);
        assert_eq!(frame.total_len(), 16);
        let encoded = frame.encode().expect("frame encodes");
        assert_eq!(&encoded[..4], &[0x10, 0x00, 0x00, 0x09]);
        let decoded = TimingAck::from_frame(&frame).expect("ack decodes");
        assert_eq!(decoded, ack);
    }
}
