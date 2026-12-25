//! Failure modes: a missing read that shows as zero or as equal, a context that counts as read
//! while it is not, and a row that opens another object than the one it names.
use super::super::{api_model, rows};
use super::*;
use kubecove_lib::models::{AppErrorKind, DeliveryObjectRef, FleetApi, compare_fleet};
use serde_json::{Value, json};

fn report(fields: Value) -> FleetContextReport {
    let mut report = json!({
        "cluster": "dev", "readAt": "2026-06-29T10:00:00Z",
        "workloads": { "available": 0, "unavailable": 0, "scaledToZero": 0, "unknown": 0 },
        "addOns": [], "certificates": [], "findings": [], "findingsOmitted": 0,
        "certificatesOmitted": 0, "coverage": [], "gaps": [],
    });
    for (key, value) in fields.as_object().unwrap() {
        report[key] = value.clone();
    }
    serde_json::from_value(report).unwrap()
}

fn slot(report: FleetContextReport) -> Slot<FleetContextReport> {
    let mut slot = Slot::new(report.cluster.clone());
    slot.settle(Ok(report));
    slot
}

fn failed(context: &str) -> Slot<FleetContextReport> {
    let mut slot = Slot::new(context.to_owned());
    slot.settle(Err(AppError::new("No answer.", AppErrorKind::Network)));
    slot
}

fn value(report: &FleetContextReport, label: &str) -> String {
    let facts = context_facts(report, None, false);
    let fact = facts.into_iter().find(|fact| fact.label == label);
    fact.unwrap().value
}

#[test]
fn an_unread_fact_never_shows_a_count() {
    let none = report(json!({ "coverage": [{ "area": "workloads", "state": "unavailable" }] }));
    for label in [
        "Kubernetes",
        "Workloads",
        "Nodes",
        "CPU requests",
        "Memory requests",
        "TLS Secrets",
    ] {
        assert_eq!(value(&none, label), NOT_READ, "{label}");
    }

    // The nodes answered and the Pods did not, so there is no request to show.
    let partial = report(json!({
        "coverage": [
            { "area": "workloads", "state": "partial", "known": 12 },
            { "area": "tlsSecrets", "state": "partial", "known": 0 },
        ],
        "nodes": {
            "total": 1, "ready": 1, "cordoned": 0, "underPressure": 0, "kubeletVersions": [],
            "resources": [{ "resource": "cpu", "allocatable": "8" }],
        },
    }));
    assert_eq!(value(&partial, "Workloads"), "0 of 12 read unavailable");
    assert_eq!(value(&partial, "CPU requests"), NOT_READ);
    assert_eq!(value(&partial, "TLS Secrets"), "0 read, incomplete");
}

#[test]
fn the_headline_counts_only_complete_answers_as_read() {
    let optional = report(json!({ "coverage": [
        { "area": "tlsSecrets", "state": "notRequested" },
        { "area": "certificates", "state": "notInstalled" },
    ] }));
    let denied = report(json!({
        "coverage": [{ "area": "nodes", "state": "unavailable" }],
    }));
    let text = |slots: &[Slot<FleetContextReport>]| headline(slots).1;
    assert_eq!(text(&[slot(optional.clone())]), "Read 1 context.");
    assert_eq!(
        text(&[slot(optional.clone()), slot(denied), failed("prod")]),
        "Incomplete: 2 of 3 contexts could not be read completely."
    );

    let mut refreshing = slot(optional.clone());
    refreshing.start(Task::ready(()));
    assert_eq!(
        text(&[slot(optional), refreshing, failed("prod")]),
        "Read 1 of 3 contexts."
    );
}

#[test]
fn a_failed_refresh_shows_no_older_counts_and_a_retry_shows_no_older_error() {
    let mut slot = slot(report(json!({})));
    slot.start(Task::ready(()));
    assert!(slot.report().is_some(), "the report stays while reading");
    slot.settle(Err(AppError::new("No answer.", AppErrorKind::Network)));
    assert!(slot.report().is_none());
    assert_eq!(slot.failure(), Some("No answer."));
    slot.start(Task::ready(()));
    assert!(slot.pending());
}

#[test]
fn a_comparison_tells_an_absent_add_on_from_an_unread_one() {
    let add_on = |version: Option<&str>| {
        let mut add_on = json!({
            "id": "coredns", "name": "CoreDNS",
            "versionSource": if version.is_some() { "imageTag" } else { "digestOnly" },
            "workload": {
                "object": { "cluster": "dev", "kind": "Deployment", "name": "coredns" },
                "available": 1, "desired": 1, "state": "available",
            },
        });
        if let Some(version) = version {
            add_on["version"] = version.into();
        }
        add_on
    };
    let with = |state: &str, add_ons: Vec<Value>| {
        let coverage = json!([{ "area": "workloads", "state": state, "known": add_ons.len() }]);
        report(json!({ "addOns": add_ons, "coverage": coverage }))
    };
    let baseline = with("complete", vec![add_on(Some("v1.12.1"))]);
    let line = |context: &FleetContextReport| {
        compare_fleet(&baseline, context)
            .iter()
            .map(|row| comparison_line(row, &baseline, context))
            .find(|line| line.starts_with("CoreDNS"))
            .unwrap()
    };
    assert_eq!(
        line(&with("complete", vec![])),
        "CoreDNS: v1.12.1 → Not found. Only in the baseline"
    );
    assert_eq!(
        line(&with("partial", vec![])),
        "CoreDNS: v1.12.1 → Not read. Unknown"
    );
    assert_eq!(
        line(&with("complete", vec![add_on(None)])),
        "CoreDNS: v1.12.1 → Unknown version. Unknown"
    );
}

#[test]
fn a_label_that_reads_like_the_rest_is_its_own_group() {
    let team = |team: &str| ContextLabels {
        environment: None,
        team: Some(team.into()),
    };
    let labels = BTreeMap::from([("b".into(), team("No team")), ("c".into(), team("Ops"))]);
    let groups = groups(["a", "b", "c"].into_iter(), &labels, Grouping::Team);
    let found: Vec<_> = groups
        .iter()
        .map(|group| (group.label.as_str(), group.contexts.join(",")))
        .collect();
    assert_eq!(
        found,
        [
            ("No team", "b".to_owned()),
            ("Ops", "c".to_owned()),
            ("No team", "a".to_owned()),
        ]
    );
    assert_ne!(groups[0].key, groups[2].key);
}

#[test]
fn a_blank_label_is_none_and_a_long_one_is_cut_between_characters() {
    assert_eq!(label("  "), None);
    assert_eq!(label(" Drift "), Some("Drift".into()));
    assert_eq!(label(&"å".repeat(50)), Some("å".repeat(40)));
}

#[test]
fn rows_put_the_worst_first_and_the_undated_last() {
    let object = |name: &str| json!({ "cluster": "dev", "kind": "Certificate", "name": name });
    let certificate = |name: &str, days: Option<i64>, state: &str| {
        let mut certificate =
            json!({ "source": "certManager", "object": object(name), "state": state });
        if let Some(days) = days {
            certificate["daysLeft"] = days.into();
        }
        certificate
    };
    let finding = |name: &str, severity: &str| {
        json!({
            "kind": "certificateExpired", "severity": severity, "object": object(name),
            "message": "It ended.",
        })
    };
    let report = report(json!({
        "certificates": [
            certificate("unknown", None, "unreadable"),
            certificate("later", Some(1), "expiring"),
            certificate("ended", Some(-2), "expired"),
        ],
        "findings": [finding("minor", "warning"), finding("major", "critical")],
    }));
    let labels: Vec<_> = rows::certificate_rows(&[&report], 50)
        .iter()
        .map(rows::Row::label)
        .collect();
    assert_eq!(
        labels,
        [
            "Open Certificate ended on dev · Expired · Ended 2 days ago · cert-manager",
            "Open Certificate later on dev · Expiring · Ends in 1 day · cert-manager",
            "Open Certificate unknown on dev · No readable date · cert-manager",
        ]
    );
    let first = rows::finding_rows(&[&report], 1);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].object.name, "major");
}

#[test]
fn a_row_opens_a_custom_kind_by_its_own_api() {
    let open = |api_version: &str, kind: &str, namespace: Option<&str>| {
        rows::object_resource(&DeliveryObjectRef {
            cluster: "prod".into(),
            api_version: Some(api_version.into()),
            kind: kind.into(),
            namespace: namespace.map(str::to_owned),
            name: "api".into(),
            uid: Some("uid".into()),
        })
    };
    let builtin = open("apps/v1", "Deployment", Some("shop"));
    assert_eq!(builtin.dynamic, None);
    assert_eq!(builtin.cluster, "prod");

    // The same kind name in another group is another kind.
    let service = open("serving.knative.dev/v1", "Service", Some("shop"));
    assert_eq!(service.dynamic, Some(true));
    assert_eq!(service.group.as_deref(), Some("serving.knative.dev"));
    assert_eq!(service.plural.as_deref(), Some("services"));

    let policy = open("example.test/v1", "NetworkPolicy", None);
    assert_eq!(policy.plural.as_deref(), Some("networkpolicies"));
    assert_eq!(policy.namespaced, Some(false));
}

#[test]
fn stored_objects_are_not_evidence_of_use() {
    let api = |fields: Value| -> FleetApi {
        let mut api = json!({
            "apiVersion": "policy/v1beta1", "kind": "PodDisruptionBudget", "change": "removed",
            "deprecatedIn": "1.21", "served": "served", "objectsComplete": true, "evidence": [],
            "evidenceObjects": 0,
        });
        for (key, value) in fields.as_object().unwrap() {
            api[key] = value.clone();
        }
        serde_json::from_value(api).unwrap()
    };
    let note = |fields: Value| api_model::evidence_note(&api(fields)).unwrap();
    assert_eq!(
        note(json!({ "storedObjects": 13 })),
        "No evidence of use was found."
    );
    assert_eq!(
        note(json!({ "objectsComplete": false })),
        "No evidence of use was found in what could be read."
    );
    let facts = api_model::api_facts(&api(json!({ "objectsComplete": false })), "1.32");
    let stored = facts.iter().find(|fact| fact.label == "Stored objects");
    assert_eq!(stored.unwrap().value, NOT_READ);
}
