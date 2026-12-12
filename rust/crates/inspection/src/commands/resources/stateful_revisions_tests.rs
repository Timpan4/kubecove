use super::*;
use crate::commands::FixedClusterAccess;
use http::{Request, Response};
use kube::{Client, client::Body};
use serde_json::json;

#[test]
fn only_owned_revisions_are_sorted_and_only_images_cross_the_boundary() {
    let mut set = StatefulSet::default();
    set.metadata.name = Some("ledger".into());
    set.metadata.uid = Some("live".into());
    set.spec.selector.match_labels = Some([("app".into(), "ledger".into())].into());
    let owner = StatefulSetTarget::from_set(&set).unwrap();
    let revision = |number: i64, uid: &str, controller: bool| {
        serde_json::from_value::<ControllerRevision>(json!({
            "metadata": {
                "name": format!("ledger-{number}"),
                "ownerReferences": [{"apiVersion":"apps/v1","kind":"StatefulSet","name":"ledger","uid":uid,"controller":controller}]
            },
            "revision": number,
            "data": {"spec":{"template":{"spec":{"containers":[{
                "name":"main","image":"example/ledger:1","env":[{"name":"PRIVATE","value":"sensitive"}]
            }]}}}}
        })).unwrap()
    };
    let mut missing = revision(2, "live", true);
    missing.data.0 = json!({"unknown":"sensitive"});
    let rows = summarize(
        &owner,
        vec![
            missing,
            revision(10, "live", true),
            revision(99, "old", true),
            revision(100, "live", false),
        ],
        [None, None],
    );
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].revision.as_deref(), Some("10"));
    assert_eq!(rows[0].images.as_deref(), Some("main: example/ledger:1"));
    assert_eq!(rows[1].images, None);
    assert!(!serde_json::to_string(&rows).unwrap().contains("sensitive"));
    set.metadata.uid = None;
    assert!(StatefulSetTarget::from_set(&set).is_err());
}

fn owned_revision(number: u32, uid: &str) -> Value {
    json!({
        "metadata": {
            "name": format!("ledger-{number}"),
            "ownerReferences": [{"apiVersion":"apps/v1","kind":"StatefulSet","name":"ledger","uid":uid,"controller":true}]
        },
        "revision": number,
        "data": {}
    })
}

async fn truncated_history(current_uid: Option<&'static str>) -> StatefulSetRevisions {
    let service = tower::service_fn(move |request: Request<Body>| {
        assert_eq!(request.method(), http::Method::GET);
        let mut status = http::StatusCode::OK;
        let body = match request.uri().path() {
            "/apis/apps/v1/namespaces/default/statefulsets/ledger" => json!({
                "metadata": {"name": "ledger", "uid": "live"},
                "spec": {"template": {}, "selector": {
                    "matchLabels": {"app":"ledger"},
                    "matchExpressions": [{"key":"tier","operator":"In","values":["db","storage"]}]
                }},
                "status": {"replicas": 1, "currentRevision":"ledger-1", "updateRevision":"ledger-100"}
            }),
            "/apis/apps/v1/namespaces/default/controllerrevisions" => {
                let query = request.uri().query().unwrap();
                assert!(
                    query
                        .split('&')
                        .any(|pair| pair == format!("limit={MAX_REVISIONS}"))
                );
                let selector = query
                    .split('&')
                    .find_map(|pair| pair.strip_prefix("labelSelector="))
                    .expect("list must use the StatefulSet selector")
                    .replace('+', " ")
                    .replace("%20", " ")
                    .replace("%3D", "=")
                    .replace("%2C", ",")
                    .replace("%28", "(")
                    .replace("%29", ")");
                assert_eq!(selector, "app=ledger,tier in (db,storage)");
                // A stale row with the same name must not suppress the current lookup.
                let items: Vec<_> = std::iter::once(owned_revision(1, "old"))
                    .chain((3..MAX_REVISIONS + 2).map(|n| owned_revision(n, "live")))
                    .collect();
                json!({"apiVersion":"apps/v1","kind":"ControllerRevisionList","metadata":{"continue":"next"},"items":items})
            }
            "/apis/apps/v1/namespaces/default/controllerrevisions/ledger-1" => {
                if let Some(uid) = current_uid {
                    owned_revision(1, uid)
                } else {
                    status = http::StatusCode::SERVICE_UNAVAILABLE;
                    json!({"status":"Failure","message":"try again","reason":"ServiceUnavailable","code":503})
                }
            }
            "/apis/apps/v1/namespaces/default/controllerrevisions/ledger-100" => {
                owned_revision(100, "live")
            }
            path => panic!("unexpected request: {path}"),
        };
        async move {
            let mut response = Response::new(Body::from(body.to_string().into_bytes()));
            *response.status_mut() = status;
            Ok::<_, std::convert::Infallible>(response)
        }
    });
    FixedClusterAccess::new(Client::new(service, "default"))
        .scope()
        .run(list_stateful_set_revisions(
            "test".into(),
            "ledger".into(),
            "default".into(),
            None,
        ))
        .await
        .unwrap()
}

#[tokio::test]
async fn mixed_selector_list_keeps_both_named_revisions_even_when_the_page_is_full() {
    let result = truncated_history(Some("live")).await;
    assert!(result.truncated);
    assert_eq!(result.revisions.len(), MAX_REVISIONS as usize);
    assert_eq!(result.revisions[0].name, "ledger-100");
    assert_eq!(result.revisions.last().unwrap().name, "ledger-1");
    assert_eq!(
        result.revisions[result.revisions.len() - 2].name,
        "ledger-4"
    );
}

#[tokio::test]
async fn named_revision_from_a_previous_owner_cannot_displace_history() {
    let result = truncated_history(Some("old")).await;
    assert_eq!(result.revisions.len(), MAX_REVISIONS as usize);
    assert_eq!(result.revisions[0].name, "ledger-100");
    assert_eq!(result.revisions.last().unwrap().name, "ledger-3");
    assert!(result.revisions.iter().all(|row| row.name != "ledger-1"));
}

#[tokio::test]
async fn transient_current_read_keeps_listed_rows_and_still_loads_update() {
    let result = truncated_history(None).await;
    assert!(result.truncated);
    assert_eq!(result.revisions.len(), MAX_REVISIONS as usize);
    assert_eq!(result.revisions[0].name, "ledger-100");
    assert_eq!(result.revisions[1].name, "ledger-51");
    assert_eq!(result.revisions.last().unwrap().name, "ledger-3");
}
