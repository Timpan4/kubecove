use super::*;
use kubecove_lib::models::AppErrorKind;
use serde_json::json;

fn app(name: &str, problem: &str) -> ArgoApplicationSummary {
    serde_json::from_value(json!({
        "name": name, "cluster": "dev", "namespace": "argocd", "project": "payments", "age": "1d",
        "uid": format!("uid-{name}"), "syncStatus": "Synced", "healthStatus": "Healthy",
        "healthAssessment": {
            "state": "unknown", "completeness": "complete", "winningSources": [], "reasons": [],
            "evidence": [],
        },
        "resourceNamespaces": [], "sources": [],
        "delivery": {
            "problem": problem, "reason": "", "readiness": "", "suspension": "",
            "freshness": "No newer spec seen",
        },
    }))
    .expect("application")
}

fn read(context: &str, apps: Result<Vec<ArgoApplicationSummary>, AppError>) -> ContextDeliveries {
    let lists = Lists {
        applications: Ok(Some(apps)),
        flux: Ok(None),
    };
    ContextDeliveries::new(context, lists, Utc::now())
}

fn context(name: &str, apps: Vec<ArgoApplicationSummary>) -> Context {
    (name.into(), Some(Arc::new(read(name, Ok(apps)))))
}

fn denied() -> AppError {
    AppError::new("denied", AppErrorKind::Forbidden)
}

fn labels(contexts: &[Context], grouping: Grouping) -> Vec<String> {
    entries(&rows(contexts), grouping, contexts)
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Group { label, count } => Some(format!("{label} {count}")),
            Entry::Row(_) => None,
        })
        .collect()
}

#[test]
fn a_denied_or_loading_context_keeps_the_list_incomplete_and_the_other_rows() {
    let contexts = [
        context("dev", vec![app("shop", "held")]),
        ("prod".into(), Some(Arc::new(read("prod", Err(denied()))))),
        ("slow".into(), None),
    ];
    let coverage: Vec<_> = contexts.iter().map(coverage).collect();
    assert_eq!(coverage[1].gaps, ["Applications: denied"]);
    assert_eq!(
        headline(&coverage),
        (
            false,
            "Incomplete list: 1 of 3 contexts could not be read completely, 1 of 3 contexts still loading.".into()
        )
    );
    assert_eq!(rows(&contexts).len(), 1);
}

#[test]
fn a_failed_refresh_keeps_earlier_rows_and_marks_them() {
    let earlier = read("dev", Ok(vec![app("shop", "noneReported")]));
    let refreshed = read("dev", Err(denied())).keep_earlier(earlier.clone());
    let undetected = ContextDeliveries::new(
        "dev",
        Lists {
            applications: Err(denied()),
            flux: Ok(None),
        },
        Utc::now(),
    )
    .keep_earlier(earlier);
    for deliveries in [refreshed, undetected] {
        let contexts = [("dev".to_owned(), Some(Arc::new(deliveries)))];
        assert_eq!(
            coverage(&contexts[0]).gaps.last().expect("gap"),
            "Applications: denied (showing 1 from an earlier read)"
        );
        assert_eq!(
            rows(&contexts)[0].facts.freshness,
            "Earlier read, last refresh failed. No newer spec seen"
        );
    }
}

#[test]
fn a_partly_read_primary_inventory_does_not_claim_a_provider_is_absent() {
    let inventory = GitOpsInventory {
        flux: Some(vec![]),
        list_error: Some(denied()),
        ..Default::default()
    };
    let deliveries = ContextDeliveries::from_inventory("dev", Some(&inventory), None, None);
    let refreshed = GitOpsInventory {
        list_error: None,
        ..inventory.clone()
    };
    let absent = |error: Option<&AppError>| {
        ContextDeliveries::from_inventory("dev", Some(&refreshed), error, None).absent
    };
    assert!(!absent(None).is_empty());
    assert!(absent(Some(&denied())).is_empty());
    let coverage = coverage(&("dev".into(), Some(Arc::new(deliveries))));
    assert_eq!(coverage.summary, "0 deliveries");
    assert_eq!(coverage.gaps, ["GitOps lists: denied"]);
}

#[test]
fn the_same_name_in_two_contexts_stays_two_targets_and_two_owners() {
    let contexts = [
        context("dev", vec![app("shop", "held")]),
        context("prod", vec![app("shop", "failed")]),
    ];
    let rows = rows(&contexts);
    let targets: Vec<_> = rows
        .iter()
        .map(|row| (row.resource.cluster.as_str(), row.uid()))
        .collect();
    assert_eq!(targets, [("prod", "uid-shop"), ("dev", "uid-shop")]);
    assert_eq!(labels(&contexts, Grouping::Problem), ["Failed 1", "Held 1"]);
    assert_eq!(labels(&contexts, Grouping::Context), ["dev 1", "prod 1"]);
    assert_eq!(
        labels(&contexts, Grouping::Owner),
        [
            "AppProject payments on prod 1",
            "AppProject payments on dev 1"
        ]
    );
}

#[test]
fn the_limit_cuts_rows_without_a_problem_first_and_counts_them() {
    let quiet = (0..ROW_LIMIT + 9)
        .map(|index| app(&format!("app-{index}"), "noneReported"))
        .collect();
    let contexts = [
        context("dev", quiet),
        context("prod", vec![app("broken", "failed")]),
    ];
    let rows = rows(&contexts);
    assert_eq!(rows[0].resource.name, "broken");
    assert_eq!(
        cut_notice(&rows).as_deref(),
        Some("Showing the worst 500 of 510 deliveries. Not shown: 10 No problem reported.")
    );
}

#[test]
fn an_applications_sync_health_and_project_come_from_its_own_row() {
    let shown = |sync: Option<&str>, health: Option<&str>, project: Option<&str>| {
        let mut app = app("shop", "held");
        app.sync_status = sync.map(str::to_string);
        app.health_status = health.map(str::to_string);
        app.project = project.map(str::to_string);
        let row = rows(&[context("dev", vec![app])]).remove(0);
        let facts = row.facts();
        (facts[0].1.to_owned(), facts[4].1.to_owned(), row.owner())
    };
    assert_eq!(
        shown(Some("OutOfSync"), Some("Degraded"), Some("payments")),
        (
            "OutOfSync".into(),
            "Degraded".into(),
            "AppProject payments".into()
        )
    );
    assert_eq!(
        shown(None, Some(""), Some("")),
        (
            "Not reported".into(),
            "Not reported".into(),
            "AppProject default".into()
        )
    );
}
