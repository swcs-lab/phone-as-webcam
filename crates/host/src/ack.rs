//! Timing feedback state for outgoing `0x09` packets.

use std::time::Instant;

use phone_as_webcam_proto::TimingAck;

/// Tracks wire timing statistics for `0x09` feedback.
///
/// Reference-host semantics:
/// - On frame N, the `0x09` packet carries the echoed phone timestamp plus the
///   previous frame's `interval` and `render_duration`.
/// - `interval` is measured from the previous `0x09` send to the current
///   frame's render start (covering decode/transfer wait); `render_duration` is
///   render end minus render start.
#[derive(Debug, Default, Clone)]
pub struct AckTracker {
    last_interval: f32,
    last_render_duration: f32,
    last_ack_send: Option<Instant>,
    sent: u64,
}

impl AckTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Build the `0x09` payload for the frame about to be decoded/rendered.
    #[must_use]
    pub fn prepare(&self, echo_ts: f32) -> TimingAck {
        TimingAck::new(echo_ts, self.last_interval, self.last_render_duration)
    }

    /// Record that a `0x09` frame carrying `echo_ts` was sent at `at`.
    pub fn record_ack_sent(&mut self, at: Instant) {
        self.last_ack_send = Some(at);
        self.sent = self.sent.saturating_add(1);
    }

    /// Record the timing of a frame that produced decoded/renderable output.
    pub fn record_frame_timing(&mut self, render_start: Instant, render_end: Instant) {
        self.last_interval = match self.last_ack_send {
            Some(sent) => render_start.saturating_duration_since(sent).as_secs_f32(),
            None => 0.0,
        };
        self.last_render_duration = render_end
            .saturating_duration_since(render_start)
            .as_secs_f32();
    }

    /// Build and record a receive-time ack: interval since the previous ack,
    /// render duration 0.
    pub fn make_receive_ack(&mut self, echo_ts: f32, now: Instant) -> TimingAck {
        let interval = match self.last_ack_send {
            Some(prev) => now.saturating_duration_since(prev).as_secs_f32(),
            None => 0.0,
        };
        self.last_ack_send = Some(now);
        self.sent = self.sent.saturating_add(1);
        TimingAck::new(echo_ts, interval, 0.0)
    }

    #[must_use]
    pub const fn last_interval(&self) -> f32 {
        self.last_interval
    }

    #[must_use]
    pub const fn last_render_duration(&self) -> f32 {
        self.last_render_duration
    }

    #[must_use]
    pub const fn sent(&self) -> u64 {
        self.sent
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn decode_start_flow_carries_previous_stats() {
        let mut t = AckTracker::new();
        let base = Instant::now();
        let ack0 = t.prepare(1.5);
        assert_eq!(ack0.echo_ts, 1.5);
        assert_eq!(ack0.interval, 0.0);
        assert_eq!(ack0.render_duration, 0.0);
        let sent0 = base;
        t.record_ack_sent(sent0);
        // Frame 1 render starts 5 ms after ack, render takes 2 ms.
        let render_start1 = base + Duration::from_millis(5);
        let render_end1 = render_start1 + Duration::from_millis(2);
        t.record_frame_timing(render_start1, render_end1);
        assert!((t.last_interval() - 0.005).abs() < 1e-4);
        assert!((t.last_render_duration() - 0.002).abs() < 1e-4);

        // The next ack carries those previous-frame stats.
        let ack1 = t.prepare(2.5);
        assert_eq!(ack1.echo_ts, 2.5);
        assert!((ack1.interval - 0.005).abs() < 1e-4);
        assert!((ack1.render_duration - 0.002).abs() < 1e-4);
        assert_eq!(t.sent(), 1);
    }

    #[test]
    fn receive_ack_interval_tracks_previous_send() {
        let mut t = AckTracker::new();
        let base = Instant::now();
        let a0 = t.make_receive_ack(0.1, base);
        assert_eq!(a0.interval, 0.0);
        assert_eq!(a0.render_duration, 0.0);
        let a1 = t.make_receive_ack(0.2, base + Duration::from_millis(33));
        assert!((a1.interval - 0.033).abs() < 1e-4);
        assert_eq!(a1.render_duration, 0.0);
        assert_eq!(t.sent(), 2);
    }
}
