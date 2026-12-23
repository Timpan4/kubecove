use super::{budget_inventory::sections, summary_watch::watched_resource_summary};
use serde_json::{Value, json};

fn status(object: &Value) -> String {
    let kind = object["kind"].as_str().unwrap();
    let watched = serde_json::from_value(object.clone()).unwrap();
    let row = watched_resource_summary(kind, "dev", &watched).expect("a watch row");
    row.status.clone().expect("a row status")
}

/// The value of a detail row. The label must occur once.
fn detail(object: &Value, label: &str) -> String {
    let sections = sections(object["kind"].as_str().unwrap(), object);
    let mut values = sections
        .iter()
        .flat_map(|section| &section.rows)
        .filter(|row| row.label == label)
        .map(|row| row.value.clone());
    let value = values.next().unwrap_or_else(|| panic!("no {label} row"));
    assert_eq!(values.next(), None, "{label} occurs twice");
    value
}

fn budget(spec: Value, status: Value) -> Value {
    json!({
        "apiVersion": "policy/v1", "kind": "PodDisruptionBudget",
        "metadata": {"name": "api", "namespace": "payments", "generation": 4},
        "spec": spec, "status": status
    })
}

fn budget_status(allowed: i32, observed: i64) -> Value {
    json!({
        "observedGeneration": observed, "disruptionsAllowed": allowed,
        "currentHealthy": 3, "desiredHealthy": 2, "expectedPods": 3
    })
}

fn quota(hard: Value, status: Value) -> Value {
    json!({
        "apiVersion": "v1", "kind": "ResourceQuota",
        "metadata": {"name": "compute", "namespace": "payments"},
        "spec": {"hard": hard}, "status": status
    })
}

#[test]
fn budget_rows_show_the_allowance_also_when_it_is_zero() {
    let allowed = budget(json!({"maxUnavailable": "25%"}), budget_status(1, 4));
    assert_eq!(
        status(&allowed),
        "Allows 1 disruption · 3/2 healthy · max unavailable 25%"
    );
    let blocked = budget(json!({"minAvailable": 2}), budget_status(0, 4));
    assert_eq!(
        status(&blocked),
        "0 allowed · 3/2 healthy · min available 2"
    );
    assert!(detail(&blocked, "Evictions").starts_with("Blocked."));
}

#[test]
fn budget_status_behind_the_spec_is_stale_even_when_it_allows_disruptions() {
    for allowed in [0, 1] {
        let stale = budget(json!({"minAvailable": 2}), budget_status(allowed, 3));
        assert_eq!(
            status(&stale),
            format!(
                "Status stale · last reported {allowed} allowed · 3/2 healthy · min available 2"
            )
        );
        assert!(detail(&stale, "Evictions").starts_with("Unknown."));
        assert_eq!(detail(&stale, "Observed generation"), "3, spec is 4");
    }
    // A controller that never reported a generation has not observed this spec.
    let mut unobserved = budget_status(1, 4);
    unobserved
        .as_object_mut()
        .unwrap()
        .remove("observedGeneration");
    let unobserved = budget(json!({"minAvailable": 2}), unobserved);
    assert!(status(&unobserved).starts_with("Status stale"));
}

#[test]
fn unreported_budget_values_are_not_read_as_zero() {
    let missing = budget(json!({"minAvailable": 2}), Value::Null);
    assert_eq!(status(&missing), "Status not reported · min available 2");
    let partial = budget(json!({"minAvailable": 2}), json!({"observedGeneration": 4}));
    assert_eq!(status(&partial), "Allowance not reported · min available 2");
    assert_eq!(detail(&partial, "Allowed disruptions"), "Not reported");
}

#[test]
fn a_zero_allowance_without_pods_differs_from_a_failed_sync() {
    let mut empty = json!({
        "observedGeneration": 4, "disruptionsAllowed": 0,
        "currentHealthy": 0, "desiredHealthy": 0, "expectedPods": 0
    });
    let spec = json!({"minAvailable": 0});
    assert!(status(&budget(spec.clone(), empty.clone())).starts_with("0 expected Pods"));
    empty["conditions"] = json!([{
        "type": "DisruptionAllowed", "status": "False", "reason": "SyncFailed",
        "message": "", "lastTransitionTime": "2026-10-01T00:00:00Z"
    }]);
    assert!(status(&budget(spec.clone(), empty.clone())).starts_with("0 allowed, sync failed"));
    // A failed sync does not advance the observed generation, so it can look like lag.
    empty["observedGeneration"] = json!(3);
    let stale = budget(spec, empty);
    assert!(status(&stale).starts_with("Status stale, sync failed"));
    assert!(detail(&stale, "Evictions").contains("reports a failed sync"));
}

#[test]
fn an_empty_budget_selector_matches_every_pod_and_a_missing_one_none() {
    let selector = |spec: Value| detail(&budget(spec, budget_status(1, 4)), "Selector");
    assert_eq!(
        selector(json!({"selector": {}})),
        "Every Pod in the namespace"
    );
    assert_eq!(selector(json!({})), "None, matches no Pods");
    assert_eq!(
        selector(json!({"selector": {
            "matchLabels": {"app": "api"},
            "matchExpressions": [{"key": "tier", "operator": "In", "values": ["web", "edge"]}]
        }})),
        "app=api, tier In (web, edge)"
    );
}

#[test]
fn quota_usage_ranks_by_amount_across_units() {
    let hard = json!({
        "limits.memory": "2Gi", "pods": "10", "requests.cpu": "2",
        "services": "5", "secrets": "0"
    });
    let used = json!({
        "limits.memory": "1536Mi", "pods": "9", "requests.cpu": "1900m",
        "services": "0", "secrets": "0"
    });
    let object = quota(hard.clone(), json!({"hard": hard, "used": used}));
    assert_eq!(
        status(&object),
        "95% requests.cpu, 1900m of 2 · 90% pods, 9 of 10 · 75% limits.memory, 1536Mi of 2Gi · +2 more"
    );
    assert_eq!(detail(&object, "Highest usage"), "requests.cpu 95%");
    // Details keep every limit, including those the row leaves out.
    assert_eq!(detail(&object, "services"), "0 of 5 · 0%");
    assert_eq!(detail(&object, "secrets"), "0 of 0 · none allowed");
}

#[test]
fn use_above_a_zero_limit_ranks_first() {
    let hard = json!({"pods": "10", "services.loadbalancers": "0"});
    let used = json!({"pods": "10", "services.loadbalancers": "1"});
    let object = quota(hard.clone(), json!({"hard": hard, "used": used}));
    assert_eq!(
        status(&object),
        "services.loadbalancers over limit, 1 of 0 · 100% pods, 10 of 10"
    );
}

#[test]
fn use_below_a_millionth_of_the_limit_is_not_shown_as_none() {
    let hard = json!({"pods": "10", "requests.storage": "2Gi"});
    let used = json!({"pods": "0", "requests.storage": "1Ki"});
    let object = quota(hard.clone(), json!({"hard": hard, "used": used}));
    assert_eq!(
        status(&object),
        "<1% requests.storage, 1Ki of 2Gi · 0% pods, 0 of 10"
    );
    assert_eq!(detail(&object, "Highest usage"), "requests.storage <1%");
}

#[test]
fn quota_status_behind_the_spec_is_stale_but_equal_notations_are_not() {
    let same = quota(
        json!({"requests.cpu": "2000m"}),
        json!({"hard": {"requests.cpu": "2"}, "used": {"requests.cpu": "1"}}),
    );
    assert_eq!(status(&same), "50% requests.cpu, 1 of 2000m");

    let changed = quota(
        json!({"pods": "20", "services": "5"}),
        json!({"hard": {"pods": "10", "secrets": "3"}, "used": {"pods": "9", "secrets": "3"}}),
    );
    assert!(status(&changed).starts_with("Usage stale · "));
    assert_eq!(
        detail(&changed, "pods"),
        "9 of 20 · 45% · still enforcing 10"
    );
    assert_eq!(
        detail(&changed, "services"),
        "usage not reported, limit 5 · not enforced yet"
    );
    assert_eq!(
        detail(&changed, "secrets"),
        "3 of 3 · 100% · removed from the spec"
    );
}

#[test]
fn unreported_quota_usage_is_not_shown_as_zero_use() {
    let object = quota(json!({"pods": "10"}), Value::Null);
    assert_eq!(
        status(&object),
        "Usage not reported · pods usage not reported, limit 10"
    );
    assert_eq!(detail(&object, "Highest usage"), "Not reported");
}

#[test]
fn quota_scopes_come_from_both_spec_fields() {
    let mut object = quota(
        json!({"pods": "10"}),
        json!({"hard": {"pods": "10"}, "used": {"pods": "1"}}),
    );
    assert_eq!(
        detail(&object, "Scopes"),
        "None, applies to the whole namespace"
    );
    object["spec"]["scopes"] = json!(["NotTerminating"]);
    object["spec"]["scopeSelector"] = json!({"matchExpressions": [
        {"scopeName": "PriorityClass", "operator": "In", "values": ["high"]}
    ]});
    assert_eq!(
        status(&object),
        "10% pods, 1 of 10 · scopes NotTerminating, PriorityClass In (high)"
    );
}

#[test]
fn other_api_groups_with_the_same_kind_names_are_not_built_in() {
    for (kind, version) in [
        ("PodDisruptionBudget", "policy/v1beta1"),
        ("ResourceQuota", "example.org/v1"),
    ] {
        let object = serde_json::from_value(json!({
            "apiVersion": version, "kind": kind,
            "metadata": {"name": "api", "namespace": "payments"}, "spec": {}
        }))
        .unwrap();
        assert!(watched_resource_summary(kind, "dev", &object).is_none());
    }
}
