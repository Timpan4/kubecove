use super::lookup::{Budget, answer, capabilities};
use super::protocol::LookupKey;
use super::*;
use kube::client::Body;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::Semaphore;

/// A cluster that answers each path from `replies` and refuses the rest with 404.
fn cluster(replies: Vec<(&'static str, u16, Value)>) -> Client {
    let (service, mut handle) =
        tower_test::mock::pair::<http::Request<Body>, http::Response<Body>>();
    tokio::spawn(async move {
        while let Some((request, send)) = handle.next_request().await {
            let path = request.uri().path().trim_end_matches('/').to_owned();
            let (code, body) = replies
                .iter()
                .find(|(known, ..)| *known == path)
                .map_or((404, failure(404, "NotFound")), |(_, code, body)| {
                    (*code, body.clone())
                });
            send.send_response(
                http::Response::builder()
                    .status(code)
                    .body(Body::from(serde_json::to_vec(&body).unwrap()))
                    .unwrap(),
            );
        }
    });
    Client::new(service, "default")
}

fn failure(code: u16, reason: &str) -> Value {
    json!({"kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
        "message": format!("cluster said {reason}"), "reason": reason, "code": code})
}

fn core_resources() -> Value {
    json!({"kind": "APIResourceList", "groupVersion": "v1", "resources": [
        {"name": "secrets", "singularName": "", "namespaced": true, "kind": "Secret",
            "verbs": ["get", "list"]}
    ]})
}

fn key(kind: &str, name: &str) -> LookupKey {
    LookupKey {
        api_version: "v1".into(),
        kind: kind.into(),
        namespace: "apps".into(),
        name: name.into(),
    }
}

#[tokio::test]
async fn only_a_missing_object_is_an_empty_lookup() {
    let client = cluster(vec![
        ("/api/v1", 200, core_resources()),
        (
            "/api/v1/namespaces/apps/secrets/denied",
            403,
            failure(403, "Forbidden"),
        ),
    ]);

    let budget = Budget::default();
    let missing = answer(&client, &budget, key("Secret", "absent"))
        .await
        .unwrap();
    assert!(missing.object.is_none());

    // Rendering on after these would generate a new password over the stored one.
    let denied = answer(&client, &budget, key("Secret", "denied"))
        .await
        .err()
        .unwrap();
    assert_eq!(denied.kind, AppErrorKind::Forbidden);
    assert!(denied.message.contains("Secret apps/denied"));
    let unserved = LookupKey {
        api_version: "example.test/v1".into(),
        ..key("Widget", "one")
    };
    assert!(answer(&client, &budget, unserved).await.is_err());
}

#[tokio::test]
async fn listed_objects_carry_their_types() {
    let client = cluster(vec![
        ("/api/v1", 200, core_resources()),
        (
            "/api/v1/namespaces/apps/secrets",
            200,
            json!({"kind": "SecretList", "apiVersion": "v1", "metadata": {},
                "items": [{"metadata": {"name": "one"}}]}),
        ),
    ]);

    let list = answer(&client, &Budget::default(), key("Secret", ""))
        .await
        .unwrap();

    let list = list.object.unwrap();
    assert_eq!(list["items"][0]["kind"], "Secret");
    assert_eq!(list["items"][0]["apiVersion"], "v1");

    // The limit is for all answers together and stops a read before its end.
    let error = answer(&client, &Budget::of(8), key("Secret", ""))
        .await
        .err()
        .unwrap();
    assert!(error.message.contains("more than 16 MiB"));
}

fn read(kind: &str, name: &str, data: Value) -> LookupAnswer {
    LookupAnswer {
        key: key(kind, name),
        object: Some(json!({"apiVersion": "v1", "kind": kind, "metadata": {}, "data": data})),
    }
}

#[test]
fn a_reason_after_a_secret_lookup_is_withheld() {
    // Cut by the template, so no comparison with the Secret can find it.
    let refused = || {
        EngineFailure::Refused(EngineError {
            code: "template".into(),
            message: "error calling fail: hunt".into(),
        })
    };
    let secret = vec![read("Secret", "auth", json!({"password": "aHVudGVyMg=="}))];
    let RenderFailure::Refused {
        message, looked_up, ..
    } = failed(refused(), secret)
    else {
        panic!("expected a refusal");
    };
    assert_eq!(message, WITHHELD);
    assert_eq!(looked_up.len(), 1);

    let other = vec![read("ConfigMap", "settings", json!({"mode": "fast"}))];
    let RenderFailure::Refused {
        message, looked_up, ..
    } = failed(refused(), other)
    else {
        panic!("expected a refusal");
    };
    assert_eq!(message, "error calling fail: hunt");
    assert_eq!(looked_up.len(), 1);

    let denied = AppError::new(
        "A template reads Secret apps/hunt, and that read failed",
        AppErrorKind::Forbidden,
    );
    let shown = withheld(denied, &[read("Secret", "auth", json!({}))]);
    assert_eq!(shown.message, WITHHELD);
    assert_eq!(shown.kind, AppErrorKind::Forbidden);
}

#[test]
fn a_secret_value_is_not_shown_as_the_name_of_the_next_lookup() {
    let (lookups, objects) = shown_lookups(vec![
        read("Secret", "auth", json!({"next": "ZGItcHJpbWFyeQ=="})),
        read("ConfigMap", "db-primary", json!({})),
    ]);

    assert_eq!(lookups[0].name.as_deref(), Some("auth"));
    assert_eq!(lookups[1].name.as_deref(), Some("[REDACTED]"));
    assert_eq!(objects.len(), 2);
}

const PATIENCE: Duration = Duration::from_secs(30);

/// Runs one second of work for each session at once and returns how many ran together.
async fn most_at_once(places: usize, sessions: &[&EngineSession]) -> usize {
    let processes = Semaphore::new(places);
    let (running, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let work = || async {
        most.fetch_max(running.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_secs(1)).await;
        running.fetch_sub(1, Ordering::SeqCst);
        Ok(())
    };
    let done = futures_util::future::join_all(
        sessions
            .iter()
            .map(|session| session.limited(&processes, PATIENCE, work())),
    )
    .await;
    assert!(done.iter().all(Result::is_ok));
    most.load(Ordering::SeqCst)
}

#[tokio::test(start_paused = true)]
async fn engine_processes_are_limited_for_a_session_and_for_the_program() {
    let (a, b, c) = <(EngineSession, EngineSession, EngineSession)>::default();
    assert_eq!(most_at_once(2, &[&a, &b, &c, &a, &b, &c]).await, 2);
    assert_eq!(most_at_once(9, &[&a, &a, &a]).await, 1);
    assert_eq!(most_at_once(9, &[&a, &b, &c]).await, 3);
}

#[tokio::test(start_paused = true)]
async fn waiting_for_the_engine_has_a_deadline() {
    let processes = Semaphore::new(1);
    let (busy, waiting) = <(EngineSession, EngineSession)>::default();
    let long = async {
        tokio::time::sleep(PATIENCE * 2).await;
        Ok(())
    };

    let (long, short) = tokio::join!(
        busy.limited(&processes, PATIENCE, long),
        waiting.limited(&processes, PATIENCE, async { Ok(()) }),
    );

    assert!(long.is_ok());
    assert!(short.unwrap_err().message.contains("busy"));
}

#[tokio::test]
async fn the_end_of_a_session_drops_its_engine_process() {
    let processes = Semaphore::new(1);
    let session = EngineSession::default();
    // Stands for the child process, which dies when its future is dropped.
    let child = Arc::new(());
    let running = Arc::clone(&child);
    let work = async move {
        let never = std::future::pending::<Result<(), AppError>>().await;
        drop(running);
        never
    };

    let (ended, ()) = tokio::join!(session.limited(&processes, PATIENCE, work), async {
        session.close();
    });

    assert_eq!(ended.unwrap_err().kind, AppErrorKind::Session);
    assert_eq!(Arc::strong_count(&child), 1);
    assert_eq!(processes.available_permits(), 1);
    let again = session
        .limited(&processes, PATIENCE, async { Ok(()) })
        .await;
    assert_eq!(again.unwrap_err().kind, AppErrorKind::Session);
}

#[tokio::test]
async fn an_api_that_does_not_answer_is_named_instead_of_left_out_silently() {
    let client = cluster(vec![
        (
            "/version",
            200,
            json!({"major": "1", "minor": "37", "gitVersion": "v1.37.2", "gitCommit": "",
                "gitTreeState": "", "buildDate": "", "goVersion": "", "compiler": "",
                "platform": ""}),
        ),
        (
            "/api",
            200,
            json!({"kind": "APIVersions", "versions": ["v1"], "serverAddressByClientCIDRs": []}),
        ),
        ("/api/v1", 200, core_resources()),
        (
            "/apis",
            200,
            json!({"kind": "APIGroupList", "apiVersion": "v1", "groups": [{
                "name": "metrics.k8s.io",
                "versions": [{"groupVersion": "metrics.k8s.io/v1", "version": "v1"}]
            }]}),
        ),
        (
            "/apis/metrics.k8s.io/v1",
            503,
            failure(503, "ServiceUnavailable"),
        ),
    ]);

    let found = capabilities(&client).await.unwrap();

    assert_eq!(found.kube_version, "v1.37.2");
    assert_eq!(found.api_versions, ["v1", "v1/Secret"]);
    assert_eq!(found.unavailable, ["metrics.k8s.io/v1"]);
}

#[tokio::test]
#[ignore = "needs the binary that scripts/helm-engine.mjs builds"]
async fn the_bundled_engine_reads_yaml_as_helm_does() {
    assert!(super::status().await.available);
    let manifests =
        ["---\n# Source: demo/templates/a.yaml\napiVersion: v1\nkind: X\nmode: 0644\non: yes\n"];

    let decoded = decode(&EngineSession::default(), &manifests).await.unwrap();

    assert_eq!(decoded[0][0].object["mode"], 420);
}
