//! The same cases as `rollout-diagnosis/history.test.ts`.
use super::super::text;
use super::*;

fn seen(kind: &str, uid: &str, facts: &[(RolloutFactField, &str)]) -> RolloutObserved {
    RolloutObserved {
        object: RolloutObjectRef {
            cluster: "dev".into(),
            api_version: "v1".into(),
            kind: kind.into(),
            namespace: "shop".into(),
            name: if kind == "Pod" { "api-0" } else { "api" }.into(),
            uid: uid.into(),
        },
        created_at: None,
        facts: facts
            .iter()
            .map(|(field, value)| RolloutFact {
                field: *field,
                value: (*value).to_owned(),
                recorded_at: None,
            })
            .collect(),
    }
}

fn pod(uid: &str, restarts: &str) -> RolloutObserved {
    seen("Pod", uid, &[(RolloutFactField::Restarts, restarts)])
}

fn deployment() -> RolloutObserved {
    seen(
        "Deployment",
        "dep",
        &[(RolloutFactField::Readiness, "0 of 1 ready")],
    )
}

fn diagnosis(state: RolloutState, observed: Vec<RolloutObserved>) -> RolloutDiagnosis {
    RolloutDiagnosis {
        cluster: "dev".into(),
        namespace: "shop".into(),
        state,
        summary: String::new(),
        health: Default::default(),
        deployment: None,
        replicas: None,
        conditions: vec![],
        new_revision: None,
        last_available: None,
        failures: vec![],
        events: vec![],
        gaps: vec![],
        next: vec![],
        observed,
        unobserved_pods: 0,
    }
}

struct Case {
    history: ObservedHistory,
    now: Time,
}

impl Case {
    fn new() -> Self {
        let mut history = ObservedHistory::default();
        history.set_scope("dev/shop".into());
        let now = DateTime::from_timestamp(1_000_000, 0).unwrap();
        Self { history, now }
    }

    fn read_as(&mut self, diagnosis: RolloutDiagnosis) -> bool {
        self.now += TimeDelta::seconds(15);
        let ticket = self.history.begin();
        self.history.observe(ticket, &diagnosis, self.now)
    }

    fn read(&mut self, observed: Vec<RolloutObserved>) -> bool {
        self.read_as(diagnosis(RolloutState::Stuck, observed))
    }

    fn watch(&mut self, uid: &str, state: WatchState, at: Time) {
        let resource = text::resource(&pod(uid, "").object);
        self.history.watch(&resource, state, at);
    }

    fn view(&self, uid: &str) -> Option<HistoryView> {
        self.history.view(&text::resource(&pod(uid, "").object))
    }

    fn changes(&self, uid: &str) -> Vec<EntryKind> {
        let groups = self.view(uid).map(|view| view.groups).unwrap_or_default();
        let group = groups.into_iter().find(|group| group.object.uid == uid);
        group.map_or_else(Vec::new, |group| {
            group.entries.into_iter().map(|entry| entry.kind).collect()
        })
    }

    fn texts(&self, uid: &str) -> Vec<String> {
        self.changes(uid).iter().map(entry_text).collect()
    }

    fn watching(&self, uid: &str) -> Vec<String> {
        let watching = self.view(uid).map(|view| view.watching).unwrap_or_default();
        watching
            .iter()
            .map(|entry| entry_text(&entry.kind))
            .collect()
    }
}

fn unwatched(kind: &EntryKind) -> Option<Time> {
    match kind {
        EntryKind::Change {
            unwatched_since, ..
        } => *unwatched_since,
        other => panic!("not a change: {other:?}"),
    }
}

#[test]
fn the_observed_time_stays_apart_from_the_time_kubernetes_recorded() {
    let mut case = Case::new();
    let mut first = pod("a", "1");
    first.facts[0].recorded_at = Some("09:00".into());
    case.read(vec![first]);
    assert!(case.view("a").is_none());
    let mut next = pod("a", "2");
    next.facts[0].recorded_at = Some("09:05".into());
    case.read(vec![next]);
    let entry = case.view("a").unwrap().groups.remove(0).entries.remove(0);
    assert_eq!(entry_text(&entry.kind), "Restarts changed from 1 to 2");
    assert_eq!(
        entry_times(&entry, str::to_owned),
        [
            format!("KubeCove observed {}", case.now.to_rfc3339()),
            "Kubernetes recorded 09:05".to_owned()
        ]
    );
}

#[test]
fn a_change_is_reported_once() {
    let mut case = Case::new();
    let changed = ["7", "7", "8", "8"].map(|restarts| case.read(vec![pod("a", restarts)]));
    assert_eq!(changed, [false, false, true, false]);
}

#[test]
fn a_difference_after_a_reconnect_is_not_a_watched_change() {
    let mut case = Case::new();
    case.read(vec![pod("a", "1")]);
    let before = case.now;
    case.watch("a", WatchState::Lost, before);
    // This read started while disconnected, so its reply cannot end the gap.
    let early = case.history.begin();
    case.watch("a", WatchState::Connected, before);
    case.now += TimeDelta::seconds(15);
    let reply = diagnosis(RolloutState::Stuck, vec![pod("a", "2")]);
    case.history.observe(early, &reply, case.now);
    assert_eq!(
        case.watching("a"),
        ["Not watching. Live updates were lost."]
    );
    let between = case.now;
    case.read(vec![pod("a", "3")]);
    let since: Vec<_> = case.changes("a").iter().map(unwatched).collect();
    assert_eq!(since, [Some(between), Some(before)]);
    assert_eq!(
        case.watching("a"),
        ["Was not watching. Live updates were lost."]
    );
    case.read(vec![pod("a", "4")]);
    assert_eq!(unwatched(&case.changes("a")[0]), None);
}

#[test]
fn failed_reads_and_long_silence_are_gaps() {
    let mut case = Case::new();
    case.read(vec![pod("a", "1")]);
    let resource = |uid| text::resource(&pod(uid, "").object);
    case.history
        .failed(&resource("other"), "not this one", case.now);
    case.history.failed(&resource("a"), "timeout", case.now);
    case.read(vec![pod("a", "1")]);
    let last = case.now;
    case.now += MAX_SILENCE;
    case.read(vec![pod("a", "2")]);
    assert_eq!(
        case.watching("a"),
        [
            "Was not watching. KubeCove was not reading these objects.",
            "Was not watching. Rollout evidence could not be read: timeout",
        ]
    );
    assert_eq!(unwatched(&case.changes("a")[0]), Some(last));
}

#[test]
fn silence_of_a_watched_pod_is_no_gap_until_its_view_reopens() {
    let mut case = Case::new();
    let quiet = |restarts| diagnosis(RolloutState::NotApplicable, vec![pod("a", restarts)]);
    case.read_as(quiet("1"));
    case.now += MAX_SILENCE;
    case.read_as(quiet("2"));
    assert!(case.watching("a").is_empty());
    case.history.open();
    case.now += MAX_SILENCE;
    case.read_as(quiet("2"));
    assert_eq!(case.watching("a").len(), 1);
}

#[test]
fn an_object_missing_from_a_read_was_not_watched_in_between() {
    let mut case = Case::new();
    case.read(vec![deployment(), pod("a", "1")]);
    let last = case.now;
    case.read_as(diagnosis(RolloutState::Healthy, vec![deployment()]));
    case.read(vec![deployment(), pod("a", "2")]);
    assert_eq!(unwatched(&case.changes("a")[0]), Some(last));
}

#[test]
fn a_recreated_pod_with_the_same_name_starts_its_own_history() {
    let mut case = Case::new();
    case.read(vec![deployment(), pod("a", "7")]);
    case.read(vec![deployment(), pod("a", "8")]);
    case.read(vec![deployment(), pod("b", "0")]);
    assert_eq!(case.texts("a"), ["Restarts changed from 7 to 8"]);
    assert_eq!(case.texts("b"), ["First observed"]);
    let groups = case.view("b").unwrap().groups;
    let groups: Vec<_> = groups
        .iter()
        .map(|group| (group.object.uid.as_str(), group.current))
        .collect();
    assert_eq!(groups, [("b", true), ("a", false)]);
}

#[test]
fn a_scope_change_clears_the_history_and_refuses_a_late_reply() {
    let mut case = Case::new();
    case.read(vec![pod("a", "1")]);
    case.read(vec![pod("a", "2")]);
    let late = case.history.begin();
    case.history.set_scope("prod/shop".into());
    let reply = diagnosis(RolloutState::Stuck, vec![pod("a", "3")]);
    case.history.observe(late, &reply, case.now);
    case.read(vec![pod("a", "4")]);
    assert!(case.view("a").is_none());
    case.read(vec![pod("a", "5")]);
    assert_eq!(case.texts("a"), ["Restarts changed from 4 to 5"]);

    // An unrelated object starts another investigation.
    case.read(vec![pod("elsewhere", "0")]);
    assert!(case.view("a").is_none() && case.view("elsewhere").is_none());
}

#[test]
fn scope_changes_discard_active_and_pending_watches() {
    for uid in ["a", "b"] {
        let mut case = Case::new();
        case.read(vec![pod("a", "1")]);
        case.watch(uid, WatchState::Unavailable("forbidden".into()), case.now);
        case.history.set_scope("dev/all".into());
        case.read(vec![pod("c", "0")]);
        assert!(case.view("c").is_none());
    }
}

#[test]
fn an_older_reply_never_overwrites_a_newer_one() {
    let mut case = Case::new();
    case.read(vec![pod("a", "1")]);
    let slow = case.history.begin();
    case.read(vec![pod("a", "2")]);
    let reply = diagnosis(RolloutState::Stuck, vec![pod("a", "1")]);
    case.history.observe(slow, &reply, case.now);
    assert_eq!(case.texts("a"), ["Restarts changed from 1 to 2"]);
}

#[test]
fn dropped_entries_and_objects_are_counted() {
    let mut case = Case::new();
    for restarts in 0..=MAX_ENTRIES + 3 {
        case.read(vec![pod("a", &restarts.to_string())]);
    }
    let view = case.view("a").unwrap();
    assert_eq!(view.total, MAX_ENTRIES);
    assert_eq!(
        dropped_text(&view.dropped.unwrap()),
        "Dropped 3 older entries to stay within the limit. Earlier history is incomplete."
    );

    let mut case = Case::new();
    case.read(vec![deployment()]);
    for index in 0..=MAX_OBJECTS {
        case.read(vec![deployment(), pod(&format!("p{index}"), "0")]);
    }
    assert!(case.view("p0").is_none() && case.view("p1").is_none());
    let view = case.view("p2").unwrap();
    assert_eq!(view.groups.len(), MAX_OBJECTS - 1);
    let dropped = view.dropped.unwrap();
    assert_eq!((dropped.entries, dropped.objects), (2, 2));
}

#[test]
fn an_unavailable_source_is_recorded_once_and_a_settled_read_does_not_bring_it_back() {
    let mut case = Case::new();
    let denied = || {
        let mut read = diagnosis(RolloutState::Stuck, vec![pod("a", "0")]);
        read.gaps = vec![kubecove_lib::models::RolloutGap {
            kind: "Event".into(),
            status: RolloutGapStatus::Denied,
            message: "Permission denied to list Events in shop.".into(),
        }];
        read
    };
    case.read_as(denied());
    case.read_as(denied());
    case.read_as(diagnosis(RolloutState::Healthy, vec![pod("a", "0")]));
    assert_eq!(
        case.watching("a"),
        ["Permission denied to list Events in shop."]
    );
    case.read(vec![pod("a", "0")]);
    assert_eq!(case.watching("a")[0], "Event evidence can be read again.");
}

#[test]
fn a_source_that_a_read_skipped_is_not_reported_as_readable_again() {
    use kubecove_lib::models::{
        RolloutEvidence, RolloutEvidenceSource, RolloutGap, RolloutReplicas, RolloutRevision,
    };
    let denied = |kind: &str| RolloutGap {
        kind: kind.into(),
        status: RolloutGapStatus::Denied,
        message: format!("Permission denied to list {kind}s in shop."),
    };
    let read = |deployment_read: bool, set_known: bool, gaps: Vec<RolloutGap>| {
        let object = deployment().object;
        RolloutDiagnosis {
            replicas: deployment_read.then(|| RolloutReplicas {
                desired: 1,
                total: 1,
                updated: 1,
                ready: 0,
                available: 0,
                affected: 0,
                evidence: RolloutEvidence {
                    source: RolloutEvidenceSource::Status,
                    object: object.clone(),
                    path: String::new(),
                },
            }),
            new_revision: set_known.then(|| RolloutRevision {
                object: object.clone(),
                revision: Some(2),
                created_at: None,
                desired: 1,
                ready: 0,
                available: 0,
                images: vec![],
                evidence: vec![],
            }),
            gaps,
            ..diagnosis(RolloutState::Stuck, vec![deployment()])
        }
    };
    let mut case = Case::new();
    case.read_as(read(true, true, vec![denied("Pod"), denied("ReplicaSet")]));
    assert_eq!(case.watching("dep").len(), 2);
    // The Deployment could not be read, so neither list was tried.
    case.read_as(read(false, false, vec![]));
    assert_eq!(case.watching("dep").len(), 2);
    // ReplicaSets were listed, but the new one is not known, so Pods were not.
    case.read_as(read(true, false, vec![]));
    let recovered = "ReplicaSet evidence can be read again.";
    assert_eq!(case.watching("dep").len(), 3);
    assert_eq!(case.watching("dep")[0], recovered);
    case.read_as(read(true, true, vec![]));
    assert_eq!(case.watching("dep")[0], "Pod evidence can be read again.");
}

#[test]
fn live_updates_are_available_again_only_once_the_watch_connects() {
    let mut case = Case::new();
    let sources = |case: &Case| {
        let mut texts = case.watching("a");
        texts.retain(|text| text.starts_with("Live updates are"));
        texts
    };
    case.read(vec![pod("a", "0")]);
    let denied = WatchState::Unavailable("forbidden".into());
    case.watch("a", denied, case.now);
    case.read(vec![pod("a", "0")]);
    let unavailable = "Live updates are unavailable: forbidden";
    for state in [WatchState::Lost, WatchState::Opening] {
        case.watch("a", state, case.now);
        case.read(vec![pod("a", "0")]);
        assert_eq!(sources(&case), [unavailable]);
    }
    case.watch("a", WatchState::Connected, case.now);
    case.read(vec![pod("a", "0")]);
    assert_eq!(
        sources(&case),
        ["Live updates are available again.", unavailable]
    );
}

#[test]
fn a_watch_that_is_already_lost_at_the_first_read_leaves_a_gap() {
    let mut case = Case::new();
    case.watch("a", WatchState::Lost, case.now);
    case.read(vec![pod("a", "1")]);
    let first = case.now;
    let lost = "watching. Live updates were lost.";
    assert_eq!(case.watching("a"), [format!("Not {lost}")]);
    case.watch("a", WatchState::Connected, case.now);
    case.read(vec![pod("a", "2")]);
    assert_eq!(unwatched(&case.changes("a")[0]), Some(first));
    assert_eq!(case.watching("a"), [format!("Was not {lost}")]);
}

#[test]
fn a_watch_that_becomes_unavailable_is_recorded_without_another_read() {
    let mut case = Case::new();
    let quiet = || diagnosis(RolloutState::NotApplicable, vec![pod("a", "1")]);
    let denied = || WatchState::Unavailable("forbidden".into());
    let unavailable = ["Live updates are unavailable: forbidden"];
    case.read_as(quiet());
    case.watch("a", denied(), case.now);
    case.watch("a", denied(), case.now);
    assert_eq!(case.watching("a"), unavailable);
    case.read_as(quiet());
    assert_eq!(case.watching("a"), unavailable);

    // A failure from before the first read is recorded with that read.
    case.history.set_scope("other".into());
    case.watch("a", denied(), case.now);
    assert!(case.watching("a").is_empty());
    case.read_as(quiet());
    assert_eq!(case.watching("a"), unavailable);
}

#[test]
fn the_watch_of_an_unrelated_resource_leaves_no_trace_in_the_followed_investigation() {
    let mut case = Case::new();
    let quiet = |uid, restarts| diagnosis(RolloutState::NotApplicable, vec![pod(uid, restarts)]);
    let denied = || WatchState::Unavailable("forbidden".into());
    case.read_as(quiet("a", "1"));
    case.watch("a", WatchState::Connected, case.now);
    for state in [
        WatchState::Opening,
        denied(),
        WatchState::Lost,
        WatchState::Connected,
    ] {
        case.watch("b", state, case.now);
    }
    // No diagnosis of the other Pod arrived before the first one is opened again.
    case.watch("a", WatchState::Connected, case.now);
    case.read_as(quiet("a", "2"));
    assert!(case.watching("a").is_empty());
    assert_eq!(unwatched(&case.changes("a")[0]), None);

    // Its first read starts another investigation with only the present state of its watch.
    case.watch("b", WatchState::Lost, case.now);
    case.watch("b", denied(), case.now);
    case.read_as(quiet("b", "0"));
    assert_eq!(
        case.watching("b"),
        ["Live updates are unavailable: forbidden"]
    );
}

#[test]
fn an_outage_before_the_first_diagnosis_is_kept_when_the_resource_belongs_to_the_investigation() {
    let mut case = Case::new();
    case.read(vec![deployment()]);
    case.watch("dep", WatchState::Connected, case.now);
    let lost = case.now + TimeDelta::seconds(1);
    case.watch("b", WatchState::Opening, case.now);
    let denied = WatchState::Unavailable("forbidden".into());
    case.watch("b", denied, case.now);
    for count in 0..5 {
        let at = lost + TimeDelta::seconds(count);
        case.watch("b", WatchState::Lost, at);
        case.watch("b", WatchState::Connected, at);
    }
    assert!(case.view("dep").is_none());
    case.read(vec![deployment(), pod("b", "0")]);
    assert_eq!(
        case.watching("b"),
        [
            "Live updates are available again.",
            "Was not watching. Live updates were lost.",
            "Live updates are unavailable: forbidden",
        ]
    );
    let gap = case.view("b").unwrap().watching.remove(1).kind;
    let EntryKind::Gap { from, to, .. } = gap else {
        panic!("not a gap: {gap:?}");
    };
    assert_eq!((from, to), (lost, Some(case.now)));
}

#[test]
fn a_finished_rollout_proves_that_its_deployment_can_be_read_again() {
    let mut case = Case::new();
    let denied = |kinds: &[&str]| {
        let gaps = kinds.iter().map(|kind| kubecove_lib::models::RolloutGap {
            kind: (*kind).into(),
            status: RolloutGapStatus::Denied,
            message: format!("Permission denied for {kind}."),
        });
        RolloutDiagnosis {
            gaps: gaps.collect(),
            ..diagnosis(RolloutState::Unknown, vec![pod("a", "1")])
        }
    };
    case.read_as(denied(&["Deployment", "Event"]));
    let healthy = diagnosis(RolloutState::Healthy, vec![deployment(), pod("a", "1")]);
    case.read_as(healthy);
    let sources = case.watching("a");
    assert_eq!(sources.len(), 3);
    assert_eq!(sources[0], "Deployment evidence can be read again.");
    case.read_as(denied(&["Deployment", "Event"]));
    let sources = case.watching("a");
    assert_eq!(sources.len(), 4);
    assert_eq!(sources[0], "Permission denied for Deployment.");
}

#[test]
fn an_open_gap_outlasts_the_entry_limit_and_still_closes() {
    let mut case = Case::new();
    case.read(vec![pod("a", "0")]);
    case.watch("a", WatchState::Lost, case.now);
    for restarts in 1..=MAX_ENTRIES + 3 {
        case.read(vec![pod("a", &restarts.to_string())]);
    }
    let lost = "watching. Live updates were lost.";
    assert_eq!(case.watching("a"), [format!("Not {lost}")]);
    let view = case.view("a").unwrap();
    assert_eq!(
        (view.total, view.dropped.unwrap().entries),
        (MAX_ENTRIES, 4)
    );
    case.watch("a", WatchState::Connected, case.now);
    case.read(vec![pod("a", &(MAX_ENTRIES + 3).to_string())]);
    assert_eq!(case.watching("a"), [format!("Was not {lost}")]);
}
