use super::*;
use serde_json::json;

fn pod() -> ResourceSummary {
    serde_json::from_value(
        json!({"name":"pod","kind":"Pod","cluster":"test","namespace":"ns","age":"1d"}),
    )
    .unwrap()
}

// Preserve deduplication, dated/undated group order, expansion keys and times.
#[test]
fn projected_rows_keep_timeline_content() {
    let summary = pod();
    let events: Vec<ResourceEventSummary> = [Some("2026-11-01T13:00:00Z"), None, Some("2026-10-31T00:00:00Z"), None].into_iter().map(|time| {
        serde_json::from_value(json!({"eventType":"Warning","reason":"BackOff","message":"retry","count":2,"lastSeen":"1m","lastSeenAt":time,"source":"test"})).unwrap()
    }).collect();
    let timezone = TimestampTimezone::Local;
    let model = Model::new(&summary, &[], &events, None, timezone);
    let expected = entries::incident_timeline(&summary, &[], &events, None);
    assert_eq!(model.items, expected);
    for (actual, expected) in model
        .groups
        .iter()
        .zip(entries::group_by_day(&expected, timezone))
    {
        assert_eq!(actual.key, expected.key);
        assert_eq!(actual.label, expected.label);
        assert_eq!(actual.rows.len(), expected.items.len());
        for (row, item) in actual.rows.iter().zip(expected.items) {
            assert_eq!(model.items[row.item], *item);
            assert_eq!(row.key, item.key());
            assert_eq!(
                row.time,
                if actual.key.is_some() {
                    entries::timeline_time(item, timezone)
                } else {
                    String::new()
                }
            );
        }
    }
}

// Failure mode: day keys, labels and clock times use the machine's timezone
// while the Timestamp timezone setting is UTC, so entries near midnight land
// under the wrong day.
#[test]
fn utc_setting_groups_and_times_entries_in_utc() {
    let events: Vec<ResourceEventSummary> = [
        ("BackOff", "2026-10-31T23:30:00Z"),
        ("Failed", "2026-11-01T00:30:00Z"),
    ]
    .into_iter()
    .map(|(reason, time)| {
        serde_json::from_value(json!({"eventType":"Warning","reason":reason,"message":"retry","count":1,"lastSeen":"1m","lastSeenAt":time,"source":"test"})).unwrap()
    })
    .collect();
    let model = Model::new(&pod(), &[], &events, None, TimestampTimezone::Utc);
    let days: Vec<_> = model
        .groups
        .iter()
        .map(|group| {
            (
                group.key.as_deref(),
                group.label.as_str(),
                group
                    .rows
                    .iter()
                    .map(|row| row.time.as_str())
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    assert_eq!(
        days,
        [
            (Some("2026-10-31"), "31 Oct 2026", vec!["23:30:00"]),
            (Some("2026-11-01"), "1 Nov 2026", vec!["00:30:00"]),
        ]
    );
}

// Failure mode: Unicode lowercasing turns `İ` into two characters, so a match
// offset taken from the lowercased text cuts the resource name to `pu`.
#[test]
fn scheduling_title_reads_the_resource_after_non_ascii_text() {
    let event: ResourceEventSummary = serde_json::from_value(json!({"eventType":"Warning","reason":"FailedScheduling","message":"İ: Insufficient cpu","count":1,"lastSeen":"1m","lastSeenAt":null,"source":"test"})).unwrap();
    let items = entries::incident_timeline(&pod(), &[], &[event], None);
    assert_eq!(
        entries::timeline_title(&items[0], "Pod"),
        "Scheduling blocked: insufficient cpu"
    );
}

// Failure mode: a Pod whose container cannot start, or restarted, has a timeline that leaves the
// container out, so it lists fewer entries than the web does for the same Pod.
#[test]
fn a_pod_lists_restarts_and_container_states() {
    let status = json!({
        "initContainerStatuses": [{ "name": "setup", "ready": true, "restartCount": 0, "state": { "terminated": { "reason": "Completed", "exitCode": 0 } } }],
        "containerStatuses": [
            { "name": "web", "ready": false, "restartCount": 0, "state": { "waiting": { "reason": "ImagePullBackOff", "message": "exit status 1" } } },
            { "name": "job", "ready": false, "restartCount": 2,
              "state": { "terminated": { "exitCode": 3, "finishedAt": "2026-11-01T14:00:00Z" } },
              "lastState": { "terminated": { "reason": "Error", "exitCode": 1, "finishedAt": "2026-11-01T13:00:00Z" } } },
        ]
    });
    let shown = |kind: &str| -> Vec<_> {
        let mut resource = serde_json::to_value(pod()).unwrap();
        resource["kind"] = kind.into();
        let resource = serde_json::from_value(resource).unwrap();
        entries::incident_timeline(&resource, &[], &[], Some(&status))
            .iter()
            .map(|item| {
                (
                    entries::timeline_title(item, kind),
                    item.detail.clone(),
                    item.timestamp.is_some(),
                )
            })
            .collect()
    };
    assert_eq!(
        shown("Pod"),
        [
            (
                "job restarted 2 times".into(),
                "2 restarts · Error".into(),
                true
            ),
            (
                "job terminated with exit code 3".into(),
                "exit 3".into(),
                true
            ),
            (
                "web waiting".into(),
                "ImagePullBackOff · exit status 1".to_owned(),
                false
            ),
        ]
    );
    // Only a Pod reports its own containers.
    assert_eq!(shown("Deployment"), []);
}

// Failure mode: a termination message that quotes the finish time is rewritten in local time.
#[test]
fn a_container_signal_keeps_the_times_its_message_quotes() {
    let finished = "2026-11-01T14:00:00Z";
    let message = format!("job finished {finished}");
    let status = json!({ "containerStatuses": [{ "name": "job", "ready": false, "restartCount": 0,
        "state": { "terminated": { "exitCode": 3, "message": message, "finishedAt": finished } } }] });
    let signals =
        crate::incident::incident_signals(&pod(), &[], &[], Some(&status), TimestampTimezone::Utc);
    assert_eq!(
        signals[0].value,
        format!("{message} · exit 3 · finished 2026-11-01 14:00:00.000 UTC")
    );
}

/// Condition and restart signals with one time in winter and one in summer.
fn dated_signals(timezone: TimestampTimezone) -> Vec<String> {
    let status = json!({
        "conditions": [{ "type": "Ready", "status": "False", "lastTransitionTime": "2026-01-15T23:30:00Z" }],
        "containerStatuses": [{ "name": "job", "ready": true, "restartCount": 1,
            "lastState": { "terminated": { "exitCode": 1, "finishedAt": "2026-07-15T23:30:00Z" } } }],
    });
    let conditions = crate::incident::condition_rows(Some(&status));
    crate::incident::incident_signals(&pod(), &conditions, &[], Some(&status), timezone)
        .into_iter()
        .map(|signal| signal.value)
        .collect()
}

// Failure mode: the incident summary uses the machine's timezone while the setting is UTC.
#[test]
fn utc_setting_shows_signal_times_in_utc() {
    assert_eq!(
        dated_signals(TimestampTimezone::Utc),
        [
            "job restarted 1 time · exit 1 · finished 2026-07-15 23:30:00.000 UTC",
            "Ready=False · since 2026-01-15 23:30:00.000 UTC",
        ]
    );
}

// Failure mode: one offset is used for every time, so times across a daylight saving change are an
// hour off. chrono reads `TZ` once, so the check runs in a child process with its own.
#[cfg(unix)]
#[test]
fn local_setting_follows_daylight_saving() {
    const CHILD: &str = "KUBECOVE_TEST_DST_CHILD";
    if std::env::var_os(CHILD).is_some() {
        assert_eq!(
            dated_signals(TimestampTimezone::Local),
            [
                "job restarted 1 time · exit 1 · finished 2026-07-16 01:30:00.000",
                "Ready=False · since 2026-01-16 00:30:00.000",
            ]
        );
        return;
    }
    let name = std::thread::current().name().unwrap().to_owned();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &name])
        .env(CHILD, "1")
        // Central European rules, spelled out so the host needs no timezone database.
        .env("TZ", "CET-1CEST,M3.5.0,M10.5.0/3")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && text.contains("1 passed"),
        "{text}"
    );
}
