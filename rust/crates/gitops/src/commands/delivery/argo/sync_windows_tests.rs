use super::*;
use serde_json::json;

const AUTOMATED: Attempt = Attempt {
    manual: false,
    started: None,
};
const MANUAL: Attempt = Attempt {
    manual: true,
    started: None,
};

fn at(text: &str) -> DateTime<Utc> {
    text.parse().unwrap()
}

fn shop() -> Selected<'static> {
    Selected {
        application: "shop",
        destination_name: "",
        destination_server: "https://kubernetes.default.svc",
        destination_namespace: "prod",
    }
}

fn window(kind: &str, schedule: &str, duration: &str, extra: &Value) -> Value {
    let mut window = json!({
        "kind": kind, "schedule": schedule, "duration": duration, "applications": ["*"],
    });
    let fields = window.as_object_mut().unwrap();
    fields.extend(extra.as_object().unwrap().clone());
    window
}

fn ask(windows: &[Value], attempt: Attempt, now: &str) -> Evaluation {
    evaluate(&json!(windows), &shop(), attempt, at(now))
}

fn indexes(facts: &[WindowFact]) -> Vec<usize> {
    facts.iter().map(|fact| fact.index).collect()
}

#[test]
fn a_deny_window_holds_across_midnight_until_it_ends() {
    let windows = [window("deny", "0 22 * * *", "4h", &json!({}))];
    for (now, access) in [
        // A window is active only after its start and before its end.
        ("2026-12-22T22:00:00Z", Access::Allowed),
        ("2026-12-22T22:00:01Z", Access::Denied),
        ("2026-12-23T01:59:59Z", Access::Denied),
        ("2026-12-23T02:00:00Z", Access::Allowed),
    ] {
        assert_eq!(ask(&windows, AUTOMATED, now).access, access, "{now}");
    }
    let held = ask(&windows, AUTOMATED, "2026-12-23T00:30:00Z");
    assert_eq!(held.next_allowed.as_deref(), Some("2026-12-23T02:00:00Z"));
    assert_eq!(
        held.denying[0].label,
        "deny window 0 (0 22 * * *, lasts 4h, UTC)"
    );
}

#[test]
fn a_closed_allow_window_denies_until_it_opens() {
    let windows = [window("allow", "0 9 * * 1-5", "8h", &json!({}))];
    // Saturday.
    let held = ask(&windows, AUTOMATED, "2026-12-26T12:00:00Z");
    assert_eq!(held.access, Access::Denied);
    assert_eq!(held.next_allowed.as_deref(), Some("2026-12-28T09:00:00Z"));
    assert_eq!(
        ask(&windows, AUTOMATED, "2026-12-28T10:00:00Z").access,
        Access::Allowed
    );
}

#[test]
fn an_active_deny_wins_over_an_open_allow_and_times_combine() {
    let windows = [
        window("allow", "0 9 * * *", "8h", &json!({})),
        window("deny", "0 8 * * *", "2h", &json!({})),
        // Continues without a break where window 1 ends.
        window("deny", "0 10 * * *", "1h", &json!({})),
    ];
    let held = ask(&windows, AUTOMATED, "2026-12-22T09:30:00Z");
    assert_eq!(indexes(&held.denying), [1]);
    assert_eq!(held.next_allowed.as_deref(), Some("2026-12-22T11:00:00Z"));
    // The allow window is over when no deny is active, so the next day decides.
    let held = ask(&windows, AUTOMATED, "2026-12-22T18:00:00Z");
    assert_eq!(indexes(&held.denying), [0]);
    assert_eq!(held.next_allowed.as_deref(), Some("2026-12-23T11:00:00Z"));
}

#[test]
fn manual_sync_needs_every_denying_window_to_permit_it() {
    let permits = window("deny", "0 8 * * *", "2h", &json!({ "manualSync": true }));
    let strict = window("deny", "0 8 * * *", "4h", &json!({}));
    let now = "2026-12-22T09:00:00Z";
    let held = ask(std::slice::from_ref(&permits), AUTOMATED, now);
    assert_eq!((held.access, held.manual_allowed), (Access::Denied, true));
    assert_eq!(
        ask(std::slice::from_ref(&permits), MANUAL, now).access,
        Access::Allowed
    );
    let both = ask(&[permits, strict], MANUAL, now);
    assert_eq!(indexes(&both.denying), [1]);
    assert_eq!(both.next_allowed.as_deref(), Some("2026-12-22T12:00:00Z"));
}

#[test]
fn selectors_combine_as_argo_cd_combines_them() {
    let base = |selectors: Value| {
        let mut window = json!({ "kind": "deny", "schedule": "* * * * *", "duration": "1h" });
        window
            .as_object_mut()
            .unwrap()
            .extend(selectors.as_object().unwrap().clone());
        evaluate(
            &json!([window]),
            &shop(),
            AUTOMATED,
            at("2026-12-22T09:00:30Z"),
        )
        .access
    };
    for (selectors, access) in [
        (json!({ "applications": ["sh*"] }), Access::Denied),
        (json!({ "applications": ["billing"] }), Access::Allowed),
        (
            json!({ "applications": ["billing"], "namespaces": ["prod"] }),
            Access::Denied,
        ),
        (json!({ "clusters": ["https://*"] }), Access::Denied),
        (json!({ "clusters": ["in-cluster"] }), Access::Allowed),
        (
            json!({ "applications": ["shop"], "namespaces": ["dev"], "andOperator": true }),
            Access::Allowed,
        ),
        (
            json!({ "applications": ["shop"], "namespaces": ["prod"], "andOperator": true }),
            Access::Denied,
        ),
        (json!({}), Access::Allowed),
        (json!({ "andOperator": true }), Access::Allowed),
    ] {
        assert_eq!(base(selectors.clone()), access, "{selectors}");
    }
}

/// A deny window on `schedule` in `zone`.
fn deny_in(zone: &str, schedule: &str, duration: &str) -> Vec<Value> {
    vec![window(
        "deny",
        schedule,
        duration,
        &json!({ "timeZone": zone }),
    )]
}

/// Checks whether the window denies at each time, and until when.
fn check(windows: &[Value], times: &[(&str, Option<&str>)]) {
    for (now, until) in times {
        let held = ask(windows, AUTOMATED, now);
        assert_eq!(held.access == Access::Denied, until.is_some(), "{now}");
        assert_eq!(held.next_allowed.as_deref(), *until, "{now}");
        assert_eq!(held.uncertain, [], "{now}");
    }
}

#[test]
fn a_window_follows_the_clock_of_its_zone() {
    // 08:00 to 18:00 in winter is 07:00 to 17:00 UTC.
    check(
        &deny_in("Europe/Stockholm", "0 8 * * *", "10h"),
        &[
            ("2026-12-22T07:30:00Z", Some("2026-12-22T17:00:00Z")),
            ("2026-12-22T17:30:00Z", None),
        ],
    );
    check(
        &deny_in("", "0 8 * * *", "10h"),
        &[
            ("2026-12-22T07:30:00Z", None),
            ("2026-12-22T17:30:00Z", Some("2026-12-22T18:00:00Z")),
        ],
    );
    // An offset of 5:30.
    check(
        &deny_in("Asia/Kolkata", "0 9 * * *", "1h"),
        &[
            ("2026-12-22T03:29:00Z", None),
            ("2026-12-22T03:31:00Z", Some("2026-12-22T04:30:00Z")),
            ("2026-12-22T04:31:00Z", None),
        ],
    );
    // Manitoba stayed on -05 in the winter of 2026, which older databases do not know.
    check(
        &deny_in("America/Winnipeg", "0 9 * * *", "1h"),
        &[
            ("2026-12-22T14:30:00Z", Some("2026-12-22T15:00:00Z")),
            ("2026-12-22T15:30:00Z", None),
        ],
    );
}

#[test]
fn a_start_in_the_skipped_hour_opens_when_the_clock_jumps() {
    // Stockholm goes from 02:00 to 03:00 at 01:00 UTC.
    check(
        &deny_in("Europe/Stockholm", "30 2 * * *", "1h"),
        &[
            ("2027-03-28T00:59:59Z", None),
            ("2027-03-28T01:00:01Z", Some("2027-03-28T01:30:00Z")),
            ("2027-03-28T01:30:00Z", None),
        ],
    );
    let opens = |duration: &str| {
        let zone = json!({ "timeZone": "Europe/Stockholm" });
        let windows = [window("allow", "30 2 * * *", duration, &zone)];
        ask(&windows, AUTOMATED, "2027-03-28T00:10:00Z").next_allowed
    };
    assert_eq!(opens("1h").as_deref(), Some("2027-03-28T01:00:00Z"));
    // A window that would also end in the skipped hour does not open that day.
    assert_eq!(opens("10m").as_deref(), Some("2027-03-29T00:30:00Z"));
}

#[test]
fn a_start_in_the_repeated_hour_opens_twice() {
    // Stockholm goes from 03:00 back to 02:00 at 01:00 UTC.
    check(
        &deny_in("Europe/Stockholm", "30 2 * * *", "1h"),
        &[
            ("2026-10-25T00:29:00Z", None),
            ("2026-10-25T00:45:00Z", Some("2026-10-25T01:00:00Z")),
            ("2026-10-25T01:10:00Z", None),
            ("2026-10-25T01:45:00Z", Some("2026-10-25T02:30:00Z")),
        ],
    );
}

#[test]
fn a_window_across_a_clock_change_ends_at_its_wall_clock_time() {
    // Saturday 22:00 to Sunday 06:00: seven hours in spring, nine in autumn.
    check(
        &deny_in("Europe/Stockholm", "0 22 * * 6", "8h"),
        &[
            ("2027-03-27T21:30:00Z", Some("2027-03-28T04:00:00Z")),
            ("2027-03-28T04:30:00Z", None),
            ("2026-10-24T20:30:00Z", Some("2026-10-25T05:00:00Z")),
            ("2026-10-25T04:30:00Z", Some("2026-10-25T05:00:00Z")),
        ],
    );
}

#[test]
fn an_unknown_zone_is_read_in_utc_and_said_so() {
    for zone in ["Europe/Stokholm", "europe/stockholm"] {
        let windows = deny_in(zone, "0 8 * * *", "10h");
        let held = ask(&windows, AUTOMATED, "2026-12-22T17:30:00Z");
        assert_eq!(held.access, Access::Denied);
        assert_eq!(held.next_allowed.as_deref(), Some("2026-12-22T18:00:00Z"));
        assert_eq!(
            held.uncertain[0].label,
            format!("deny window 0 (0 8 * * *, lasts 10h, {zone})")
        );
    }
}

#[test]
fn a_zone_only_the_controller_knows_leaves_the_answer_open_where_it_matters() {
    let now = "2026-12-22T09:00:00Z";
    let local = deny_in("Local", "0 8 * * *", "10h").remove(0);
    let inline = deny_in("", "CRON_TZ=Asia/Tokyo 0 8 * * *", "10h").remove(0);
    for window in [&local, &inline] {
        let unknown = ask(std::slice::from_ref(window), AUTOMATED, now);
        assert_eq!(unknown.access, Access::Unknown);
        assert_eq!(indexes(&unknown.uncertain), [0]);
    }
    // A UTC window denies whatever the other one does, but when that ends is unknown.
    let utc = window("deny", "0 8 * * *", "2h", &json!({}));
    let held = ask(&[local, utc], AUTOMATED, now);
    assert_eq!(
        (held.access, indexes(&held.denying)),
        (Access::Denied, vec![1])
    );
    assert_eq!(held.next_allowed, None);
    assert!(held.no_next.is_some());
    // An open UTC allow window makes a second allow window irrelevant.
    let open = window("allow", "0 8 * * *", "2h", &json!({}));
    let other = window("allow", "0 1 * * *", "1h", &json!({ "timeZone": "Local" }));
    assert_eq!(ask(&[open, other], AUTOMATED, now).access, Access::Allowed);
}

#[test]
fn an_invalid_window_denies_and_keeps_its_place() {
    let windows = [
        window("deny", "0 22 * * *", "1h", &json!({})),
        window("allow", "@daily", "1h", &json!({})),
    ];
    let held = ask(&windows, MANUAL, "2026-12-22T09:00:00Z");
    assert!(held.invalid);
    assert_eq!(
        (held.access, indexes(&held.denying)),
        (Access::Denied, vec![1])
    );
    assert_eq!(held.next_allowed, None);
}

#[test]
fn a_window_without_an_end_has_no_next_time() {
    for schedule in ["* * * * *", "0 0 30 2 *"] {
        let held = ask(
            &[window("deny", schedule, "2h", &json!({}))],
            AUTOMATED,
            "2026-12-22T09:00:30Z",
        );
        assert_eq!(held.access, Access::Denied, "{schedule}");
        assert_eq!(held.next_allowed, None, "{schedule}");
        assert!(held.no_next.is_some(), "{schedule}");
    }
}

#[test]
fn a_running_sync_overruns_only_where_every_denying_window_permits_it() {
    let running = |started: &str| Attempt {
        manual: false,
        started: Some(at(started)),
    };
    let now = "2026-12-22T09:00:00Z";
    let overrun = [window(
        "deny",
        "0 8 * * *",
        "2h",
        &json!({ "syncOverrun": true }),
    )];
    assert_eq!(
        ask(&overrun, running("2026-12-22T07:55:00Z"), now).access,
        Access::Allowed
    );
    assert_eq!(
        ask(&overrun, running("2026-12-22T08:30:00Z"), now).access,
        Access::Denied
    );
    let strict = [window("deny", "0 8 * * *", "2h", &json!({}))];
    assert_eq!(
        ask(&strict, running("2026-12-22T07:55:00Z"), now).access,
        Access::Denied
    );
}

#[test]
fn windows_that_start_or_end_within_a_second_are_timed_exactly() {
    let brief = [window("allow", "0 9 * * *", "500ms", &json!({}))];
    let held = ask(&brief, AUTOMATED, "2026-12-22T08:00:00Z");
    assert_eq!(held.next_allowed.as_deref(), Some("2026-12-22T09:00:00Z"));

    let deny = [window("deny", "0 9 * * *", "1.5s", &json!({}))];
    let held = ask(&deny, AUTOMATED, "2026-12-22T09:00:01Z");
    let until = held.next_allowed.unwrap();
    assert_eq!(until, "2026-12-22T09:00:01.500Z");
    assert_eq!(ask(&deny, AUTOMATED, &until).access, Access::Allowed);
}

#[test]
fn a_held_overrun_resumes_when_the_strict_window_ends() {
    let running = Attempt {
        manual: false,
        started: Some(at("2026-12-22T07:55:00Z")),
    };
    let windows = [
        window("deny", "0 8 * * *", "2h", &json!({})),
        window("deny", "0 8 * * *", "4h", &json!({ "syncOverrun": true })),
    ];
    let now = "2026-12-22T09:00:00Z";
    let held = ask(&windows, running, now);
    assert_eq!(held.access, Access::Denied);
    assert_eq!(held.next_allowed.as_deref(), Some("2026-12-22T10:00:00Z"));
    // A sync that has not started cannot overrun.
    let next = ask(&windows, AUTOMATED, now).next_allowed;
    assert_eq!(next.as_deref(), Some("2026-12-22T12:00:00Z"));
}

#[test]
fn an_unevaluated_window_leaves_an_overrun_open() {
    let running = |started: &str| Attempt {
        manual: false,
        started: Some(at(started)),
    };
    let now = "2026-12-22T09:00:00Z";
    let windows = [
        window("deny", "0 8 * * *", "2h", &json!({ "syncOverrun": true })),
        deny_in("Local", "0 20 * * *", "1h").remove(0),
    ];
    let open = ask(&windows, running("2026-12-22T07:55:00Z"), now);
    assert_eq!(open.access, Access::Unknown);
    // It started inside the known window, so nothing lets it overrun.
    let held = ask(&windows, running("2026-12-22T08:30:00Z"), now);
    assert_eq!(held.access, Access::Denied);
}
