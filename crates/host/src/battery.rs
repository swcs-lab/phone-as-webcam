//! Phone battery state decoded from `0x10` button 13 telemetry frames.
//!
//! The Android sender reports the battery percentage once per second. The host
//! keeps the last valid value separately from the transient button event so
//! unrelated controls (zoom, torch, mirror) cannot overwrite it.

use std::{
    fmt,
    time::{
        Duration,
        Instant,
    },
};

/// A readout older than this is considered stale (three missed 1 Hz updates).
pub const BATTERY_STALE_AFTER: Duration = Duration::from_secs(5);
/// At or below this percentage the battery is reported as low.
pub const BATTERY_LOW_PERCENT: u8 = 20;
/// At or below this percentage the battery is reported as critical.
pub const BATTERY_CRITICAL_PERCENT: u8 = 10;

/// Coarse battery warning level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryLevel {
    Normal,
    Low,
    Critical,
}

impl BatteryLevel {
    /// Classifies an already validated percentage (`0..=100`).
    #[must_use]
    pub const fn for_percent(percent: u8) -> Self {
        if percent <= BATTERY_CRITICAL_PERCENT {
            Self::Critical
        } else if percent <= BATTERY_LOW_PERCENT {
            Self::Low
        } else {
            Self::Normal
        }
    }
}

impl fmt::Display for BatteryLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Normal => "normal",
            Self::Low => "low",
            Self::Critical => "critical",
        })
    }
}

/// Most recent valid phone battery reading and when it arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhoneBattery {
    percent: u8,
    updated_at: Instant,
}

impl PhoneBattery {
    /// Validates a raw button value; accepts `0..=100` only.
    #[must_use]
    pub fn from_raw(raw: i32, now: Instant) -> Option<Self> {
        let percent = u8::try_from(raw).ok()?;
        Self::from_percent(percent, now)
    }

    /// Builds a reading from an already validated percentage.
    #[must_use]
    pub const fn from_percent(percent: u8, now: Instant) -> Option<Self> {
        if percent > 100 {
            None
        } else {
            Some(Self {
                percent,
                updated_at: now,
            })
        }
    }

    /// Percentage in `0..=100`.
    #[must_use]
    pub const fn percent(self) -> u8 {
        self.percent
    }

    /// Instant when this reading arrived.
    #[must_use]
    pub const fn updated_at(self) -> Instant {
        self.updated_at
    }

    /// Warning level for this reading.
    #[must_use]
    pub const fn level(self) -> BatteryLevel {
        BatteryLevel::for_percent(self.percent)
    }

    /// Time elapsed since this reading arrived.
    #[must_use]
    pub fn age(self, now: Instant) -> Duration {
        now.saturating_duration_since(self.updated_at)
    }

    /// Whether no update has arrived for more than [`BATTERY_STALE_AFTER`].
    #[must_use]
    pub fn is_stale(self, now: Instant) -> bool {
        self.age(now) > BATTERY_STALE_AFTER
    }
}

/// Interesting battery transitions worth logging in a headless session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryNotice {
    First { percent: u8, level: BatteryLevel },
    Low { percent: u8 },
    Critical { percent: u8 },
    Recovered { percent: u8 },
}

impl fmt::Display for BatteryNotice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::First { percent, level } => write!(f, "battery {percent}% ({level})"),
            Self::Low { percent } => write!(f, "battery low {percent}%"),
            Self::Critical { percent } => write!(f, "battery critical {percent}%"),
            Self::Recovered { percent } => write!(f, "battery recovered {percent}%"),
        }
    }
}

/// Tracks the previous battery level so per-second telemetry only logs on the
/// first reading and on level transitions.
#[derive(Debug, Clone, Copy, Default)]
pub struct BatteryChangeTracker {
    level: Option<BatteryLevel>,
}

impl BatteryChangeTracker {
    #[must_use]
    pub const fn new() -> Self {
        Self { level: None }
    }

    /// Observes a validated percentage and returns a notice only when it is the
    /// first reading or crosses into a different warning level.
    pub fn observe(&mut self, percent: u8) -> Option<BatteryNotice> {
        let level = BatteryLevel::for_percent(percent);
        let previous = self.level.replace(level);
        match (previous, level) {
            (None, _) => Some(BatteryNotice::First { percent, level }),
            (Some(old), new) if old == new => None,
            (_, BatteryLevel::Normal) => Some(BatteryNotice::Recovered { percent }),
            (_, BatteryLevel::Low) => Some(BatteryNotice::Low { percent }),
            (_, BatteryLevel::Critical) => Some(BatteryNotice::Critical { percent }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_raw_percentages() {
        let now = Instant::now();
        for invalid in [-1, 101, 255, i32::MIN, i32::MAX] {
            assert!(PhoneBattery::from_raw(invalid, now).is_none());
        }
        for valid in 0..=100 {
            let battery = PhoneBattery::from_raw(i32::from(valid), now).unwrap();
            assert_eq!(battery.percent(), valid);
            assert_eq!(battery.updated_at(), now);
        }
        assert!(PhoneBattery::from_percent(101, now).is_none());
    }

    #[test]
    fn classifies_low_and_critical_boundaries() {
        assert_eq!(BatteryLevel::for_percent(100), BatteryLevel::Normal);
        assert_eq!(BatteryLevel::for_percent(21), BatteryLevel::Normal);
        assert_eq!(BatteryLevel::for_percent(20), BatteryLevel::Low);
        assert_eq!(BatteryLevel::for_percent(11), BatteryLevel::Low);
        assert_eq!(BatteryLevel::for_percent(10), BatteryLevel::Critical);
        assert_eq!(BatteryLevel::for_percent(0), BatteryLevel::Critical);
    }

    #[test]
    fn staleness_uses_more_than_five_seconds() {
        let t0 = Instant::now();
        let battery = PhoneBattery::from_percent(50, t0).unwrap();
        assert!(!battery.is_stale(t0));
        assert!(!battery.is_stale(t0 + Duration::from_millis(4999)));
        assert!(!battery.is_stale(t0 + Duration::from_secs(5)));
        assert!(battery.is_stale(t0 + Duration::from_millis(5001)));
        assert_eq!(battery.age(t0 + Duration::from_secs(12)).as_secs(), 12);
    }

    #[test]
    fn change_tracker_logs_first_and_transitions_only() {
        let mut tracker = BatteryChangeTracker::new();
        assert_eq!(
            tracker.observe(87),
            Some(BatteryNotice::First {
                percent: 87,
                level: BatteryLevel::Normal
            })
        );
        assert_eq!(tracker.observe(86), None);
        assert_eq!(
            tracker.observe(20),
            Some(BatteryNotice::Low { percent: 20 })
        );
        assert_eq!(tracker.observe(19), None);
        assert_eq!(
            tracker.observe(10),
            Some(BatteryNotice::Critical { percent: 10 })
        );
        assert_eq!(tracker.observe(9), None);
        assert_eq!(
            tracker.observe(11),
            Some(BatteryNotice::Low { percent: 11 })
        );
        assert_eq!(
            tracker.observe(35),
            Some(BatteryNotice::Recovered { percent: 35 })
        );
        assert_eq!(tracker.observe(36), None);

        let mut starts_low = BatteryChangeTracker::new();
        assert_eq!(
            starts_low.observe(5),
            Some(BatteryNotice::First {
                percent: 5,
                level: BatteryLevel::Critical
            })
        );
        assert_eq!(starts_low.observe(6), None);
    }
}
