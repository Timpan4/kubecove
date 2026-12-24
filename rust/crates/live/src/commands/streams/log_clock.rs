//! Compares line timestamps with the time the lines arrive. The node writes the timestamp,
//! so a steady difference means that its clock and this one disagree.
use chrono::{DateTime, Utc};
use std::time::Duration;
use tokio::time::Instant;

const TOLERANCE_SECONDS: i64 = 5;
/// The replayed tail is old by design, so only later lines can count as behind.
const REPLAY: Duration = Duration::from_secs(5);

pub(super) struct LogClock {
    opened: Instant,
    /// Seconds the newest line is ahead of its arrival. `None` within the tolerance.
    pub(super) offset: Option<i64>,
}

impl LogClock {
    pub(super) fn new() -> Self {
        Self {
            opened: Instant::now(),
            offset: None,
        }
    }

    /// Whether the line changed `offset`.
    pub(super) fn observe(&mut self, line: &str, now: DateTime<Utc>) -> bool {
        let stamp = line.split(' ').next().unwrap_or_default();
        let Ok(stamp) = DateTime::parse_from_rfc3339(stamp) else {
            return false;
        };
        let ahead = stamp.signed_duration_since(now).num_seconds();
        if ahead < TOLERANCE_SECONDS && self.opened.elapsed() < REPLAY {
            return false;
        }
        let offset = Some(ahead).filter(|ahead| ahead.abs() >= TOLERANCE_SECONDS);
        let same = match (self.offset, offset) {
            (Some(old), Some(new)) => (old - new).abs() < TOLERANCE_SECONDS,
            (old, new) => old == new,
        };
        if !same {
            self.offset = offset;
        }
        !same
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Failure modes: a replayed old line counts as skew, jitter is reported line by line, or
    // the notice stays after the clocks agree again.
    #[tokio::test(start_paused = true)]
    async fn only_a_lasting_difference_of_live_lines_is_reported() {
        let now = DateTime::parse_from_rfc3339("2026-06-29T10:00:00Z")
            .unwrap()
            .to_utc();
        let mut clock = LogClock::new();
        assert!(!clock.observe("2026-06-29T09:00:00Z replayed", now));
        assert!(clock.observe("2026-06-29T10:00:42.5Z ahead", now));
        assert_eq!(clock.offset, Some(42));
        tokio::time::advance(REPLAY).await;
        assert!(!clock.observe("2026-06-29T10:00:44Z jitter", now));
        assert!(!clock.observe("no timestamp", now));
        assert!(clock.observe("2026-06-29T10:00:01Z agrees", now));
        assert_eq!(clock.offset, None);
        assert!(clock.observe("2026-06-29T09:59:30Z behind", now));
        assert_eq!(clock.offset, Some(-30));
    }
}
