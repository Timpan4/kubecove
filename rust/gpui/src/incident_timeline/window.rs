//! The period that evidence covers, ported from
//! `src/features/resource-detail/evidence-window.ts`.

use crate::incident::millis;
use chrono::DateTime;
use kubecove_lib::models::LogTimeRange;

const MARGIN_SECONDS: i64 = 60;

/// `evidenceWindow`: a minute on either side, in whole seconds like the range fields of the
/// log view. None when nothing has a time.
pub fn evidence_window<'a>(
    timestamps: impl IntoIterator<Item = Option<&'a str>>,
) -> Option<LogTimeRange> {
    let times: Vec<_> = timestamps.into_iter().filter_map(millis).collect();
    let instant = |seconds: i64| {
        DateTime::from_timestamp(seconds, 0)
            .map(|time| time.format("%Y-%m-%dT%H:%M:%SZ").to_string())
    };
    let (first, last) = (*times.iter().min()?, *times.iter().max()?);
    let end = last.div_euclid(1000) + i64::from(last.rem_euclid(1000) > 0);
    Some(LogTimeRange {
        start: instant(first.div_euclid(1000) - MARGIN_SECONDS)?,
        end: instant(end + MARGIN_SECONDS)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_spans_dated_evidence_in_whole_seconds() {
        let window = evidence_window([
            Some("2026-06-29T10:05:00.200Z"),
            None,
            Some("not a time"),
            Some("2026-06-29T12:01:30.900+02:00"),
        ])
        .unwrap();
        assert_eq!(window.start, "2026-06-29T10:00:30Z");
        assert_eq!(window.end, "2026-06-29T10:06:01Z");
        assert!(evidence_window([None, Some("soon")]).is_none());
    }
}
