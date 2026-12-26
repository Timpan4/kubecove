use super::super::opencost::read;
use super::{Answer, CONTEXT, NOW, Query, TestStore, cluster};
use crate::models::{
    AppErrorKind, CostAllocation, CostAllocationRequest, CostGrouping, ExternalProviderKind,
    MetricCoverage, MetricTarget,
};
use chrono::DateTime;
use serde_json::{Map, Value, json};

const HOUR: i64 = 3_600;
const START: i64 = NOW - 4 * HOUR;

fn request(provider_id: String, namespaces: &[&str]) -> CostAllocationRequest {
    CostAllocationRequest {
        provider_id,
        cluster_context: CONTEXT.into(),
        namespaces: namespaces.iter().map(|name| (*name).to_owned()).collect(),
        grouping: CostGrouping::Namespace,
        workload: None,
        start: START,
        end: NOW,
        kubeconfig_env_var: None,
    }
}

fn allocation(hour: i64, cluster: &str, namespace: &str, cost: f64) -> Value {
    let start = DateTime::from_timestamp(START + hour * HOUR, 0)
        .unwrap()
        .to_rfc3339();
    json!({
        "properties": { "cluster": cluster, "namespace": namespace },
        "window": { "start": start, "end": start },
        "minutes": 60.0,
        "cpuCoreHours": 2.0, "ramByteHours": 1024.0,
        "cpuCost": cost / 2.0, "ramCost": cost / 2.0, "totalCost": cost
    })
}

fn set(rows: &[(&str, Value)]) -> Value {
    Value::Object(
        rows.iter()
            .map(|(name, row)| ((*name).to_owned(), row.clone()))
            .collect::<Map<_, _>>(),
    )
}

fn answer(sets: &[Value]) -> Answer {
    (200, json!({ "code": 200, "data": sets }).to_string())
}

async fn ask(
    namespaces: &[&str],
    labels: &[(&str, &str)],
    provider: impl Fn(&str, &Query) -> Option<Answer> + Send + Sync + 'static,
) -> CostAllocation {
    let store = TestStore::new();
    let id = store.proxied(ExternalProviderKind::OpenCost, labels);
    let access = cluster(provider);
    read(&store.providers, &access, &request(id, namespaces), NOW)
        .await
        .unwrap()
}

#[tokio::test]
async fn intervals_add_up_and_idle_cost_stays_apart() {
    let cost = ask(&[], &[], |path, query| {
        assert_eq!(path, "/allocation");
        assert_eq!(query["step"], "1h");
        assert_eq!(query["includeIdle"], "true");
        let sets: Vec<_> = (0..4)
            .map(|hour| {
                set(&[
                    ("one/shop", allocation(hour, "one", "shop", 1.0)),
                    ("one/__idle__", allocation(hour, "one", "", 0.5)),
                ])
            })
            .collect();
        Some(answer(&sets))
    })
    .await;
    assert_eq!(cost.coverage, MetricCoverage::Complete);
    assert_eq!(cost.rows.len(), 1);
    assert_eq!(cost.rows[0].cost, Some(4.0));
    assert_eq!(cost.rows[0].cpu_core_hours, Some(8.0));
    assert_eq!(cost.idle_cost, Some(2.0));
    assert_eq!(cost.currency, None);
}

#[tokio::test]
async fn a_missing_interval_is_a_gap_whether_empty_or_left_out() {
    for middle in [vec![], vec![set(&[]), set(&[])]] {
        let cost = ask(&["shop"], &[], move |_, _| {
            let mut sets = vec![set(&[("one/shop", allocation(0, "one", "shop", 1.0))])];
            sets.extend(middle.clone());
            sets.push(set(&[("one/shop", allocation(3, "one", "shop", 1.0))]));
            Some(answer(&sets))
        })
        .await;
        assert_eq!(cost.coverage, MetricCoverage::Partial);
        assert_eq!(cost.gaps.len(), 1);
        assert_eq!(
            (cost.gaps[0].start, cost.gaps[0].end),
            (START + HOUR, START + 3 * HOUR)
        );
        assert_eq!(cost.rows[0].cost, Some(2.0));
        assert_eq!(cost.rows[0].covered, Some(0.5));
    }
}

#[tokio::test]
async fn use_without_a_price_has_no_cost_instead_of_zero() {
    let cost = ask(&["shop"], &[], |_, _| {
        let sets: Vec<_> = (0..4)
            .map(|hour| set(&[("one/shop", allocation(hour, "one", "shop", 0.0))]))
            .collect();
        Some(answer(&sets))
    })
    .await;
    assert_eq!(cost.rows[0].cost, None);
    assert_eq!(cost.rows[0].cpu_core_hours, Some(8.0));
    assert_eq!(cost.coverage, MetricCoverage::Partial);
}

#[tokio::test]
async fn no_allocation_is_no_data() {
    let cost = ask(&["shop"], &[], |_, _| Some(answer(&[]))).await;
    assert_eq!(cost.coverage, MetricCoverage::NoData);
    assert_eq!(cost.rows.len(), 0);
}

#[tokio::test]
async fn namespaces_without_access_and_other_clusters_stay_out() {
    let sets = |query: &Query| {
        assert_eq!(query["includeIdle"], "false");
        let sets: Vec<_> = (0..4)
            .map(|hour| {
                set(&[
                    ("one/shop", allocation(hour, "one", "shop", 1.0)),
                    ("one/secret", allocation(hour, "one", "secret", 7.0)),
                    ("two/shop", allocation(hour, "two", "shop", 9.0)),
                ])
            })
            .collect();
        Some(answer(&sets))
    };
    let cost = ask(
        &["shop", "secret"],
        &[("cluster", "one")],
        move |_, query| sets(query),
    )
    .await;
    assert_eq!(cost.rows.len(), 1);
    assert_eq!(cost.rows[0].cost, Some(4.0));
    assert!(cost.message.unwrap().contains("secret"));

    let unpinned = ask(&["shop"], &[], move |_, query| sets(query)).await;
    assert_eq!(unpinned.coverage, MetricCoverage::Failed);
    assert_eq!(unpinned.rows.len(), 0);
}

#[tokio::test]
async fn without_access_to_any_namespace_nothing_is_requested() {
    let store = TestStore::new();
    let id = store.proxied(ExternalProviderKind::OpenCost, &[]);
    let access = cluster(|_, _| panic!("the provider was asked"));
    let error = read(&store.providers, &access, &request(id, &["secret"]), NOW)
        .await
        .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Forbidden);
}

// Failure mode: a Pod of a Deployment names only its `ReplicaSet`, which has no cost of its own.
#[tokio::test]
async fn the_owners_of_a_pod_lead_to_its_deployment_or_say_why_not() {
    let store = TestStore::new();
    let id = store.proxied(ExternalProviderKind::OpenCost, &[]);
    let access = cluster(|_, _| {
        Some(answer(&[set(&[(
            "one/shop",
            allocation(0, "one", "shop", 1.0),
        )])]))
    });
    let mut request = request(id, &["shop"]);
    let denied = "Owner ReplicaSet other-1: you have no permission.";
    for (kind, name, owners, message) in [
        (
            "Pod",
            "api-1-a",
            vec!["ReplicaSet api-1", "Deployment api"],
            None,
        ),
        ("ReplicaSet", "api-1", vec!["Deployment api"], None),
        ("Pod", "other-1-a", vec!["ReplicaSet other-1"], Some(denied)),
        ("Deployment", "api", vec![], None),
    ] {
        request.workload = Some(MetricTarget {
            kind: kind.into(),
            namespace: "shop".into(),
            name: name.into(),
        });
        let cost = read(&store.providers, &access, &request, NOW)
            .await
            .unwrap();
        let found: Vec<_> = cost
            .owners
            .iter()
            .map(|owner| format!("{} {}", owner.kind, owner.name))
            .collect();
        assert_eq!(found, owners, "{kind} {name}");
        assert_eq!(cost.owners_message.as_deref(), message, "{kind} {name}");
        assert_eq!(cost.rows.len(), 1);
    }
}

#[tokio::test]
async fn namespace_coverage_excludes_idle_and_unrequested_allocations() {
    let cost = ask(&["shop"], &[], |_, query| {
        assert_eq!(query["includeIdle"], "false");
        Some(answer(&[
            set(&[
                ("one/shop", allocation(0, "one", "shop", 1.0)),
                ("one/__idle__", allocation(0, "one", "shop", 9.0)),
            ]),
            set(&[("one/secret", allocation(1, "one", "secret", 7.0))]),
            set(&[("one/secret", allocation(2, "one", "secret", 7.0))]),
            set(&[("one/shop", allocation(3, "one", "shop", 1.0))]),
        ]))
    })
    .await;
    assert_eq!(cost.idle_cost, None);
    assert_eq!(cost.coverage, MetricCoverage::Partial);
    assert_eq!(cost.rows.len(), 1);
    assert_eq!(cost.rows[0].cost, Some(2.0));
    assert_eq!(cost.rows[0].covered, Some(0.5));
    assert_eq!(cost.gaps.len(), 1);
    assert_eq!(
        (cost.gaps[0].start, cost.gaps[0].end),
        (START + HOUR, START + 3 * HOUR)
    );
}

#[tokio::test]
async fn identified_and_unidentified_allocations_cannot_share_a_report() {
    let cost = ask(&["shop"], &[], |_, _| {
        let mut unknown = allocation(1, "one", "shop", 7.0);
        unknown["properties"]["cluster"] = Value::Null;
        Some(answer(&[
            set(&[("one/shop", allocation(0, "one", "shop", 1.0))]),
            set(&[("shop", unknown)]),
        ]))
    })
    .await;
    assert_eq!(cost.coverage, MetricCoverage::Failed);
    assert_eq!(cost.rows.len(), 0);
}
