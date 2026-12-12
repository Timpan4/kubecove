use super::*;
use crate::models::LogTimeRange;

fn range() -> LogTimeRange {
    LogTimeRange {
        start: "2026-06-29T10:00:00Z".into(),
        end: "2026-06-29T10:01:00Z".into(),
    }
}

#[test]
fn previous_and_range_are_snapshots_but_relative_windows_follow() {
    let relative = log_params(None, Some(200), Some(300), false, None);
    assert!(relative.follow && !relative.previous);
    assert_eq!(relative.since_seconds, Some(300));
    let previous = log_params(Some("api".into()), Some(200), Some(300), true, None);
    assert!(previous.previous && !previous.follow);
    assert_eq!(previous.container.as_deref(), Some("api"));
    let window = validate_range(Some(&range()), None).unwrap().unwrap();
    let snapshot = log_params(None, Some(200), None, false, Some(window));
    assert!(!snapshot.previous && !snapshot.follow && snapshot.timestamps);
    assert_eq!(snapshot.since_time, Some(window.start));
}

#[test]
fn rejects_mixed_relative_and_absolute_or_invalid_windows() {
    assert!(validate_range(Some(&range()), Some(300)).is_err());
    for end in ["bad", "2026-06-29T09:00:00Z", "2026-06-29T10:00:00Z"] {
        let invalid = LogTimeRange {
            end: end.into(),
            ..range()
        };
        assert!(validate_range(Some(&invalid), None).is_err());
    }
}

#[test]
fn only_kubernetes_timestamps_inside_the_half_open_interval_match() {
    let window = validate_range(Some(&range()), None).unwrap().unwrap();
    assert!(window.contains("2026-06-29T10:00:00Z start"));
    assert!(window.contains("2026-06-29T12:00:59.999999999+02:00 last"));
    assert!(!window.contains("2026-06-29T10:01:00Z end"));
    assert!(!window.contains("2026-06-29T09:59:59Z early"));
    assert!(!window.contains("message time=2026-06-29T10:00:10Z"));
}
