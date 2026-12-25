// Failure modes (ADR 0056): a partial user list looks complete, a watch swallows a deletion
// or an unreadable object, a creation race returns someone else's failure, and a server
// account with workload or unconstrained impersonation rights passes the self-check.
use super::*;
use http::{Method, Request, Response};
use kube::client::Body;
use serde_json::Value;
use std::sync::Mutex;

type Answer = Arc<dyn Fn(&Method, &str, &Value) -> (u16, String) + Send + Sync>;

pub(super) fn client(
    answer: impl Fn(&Method, &str, &Value) -> (u16, String) + Send + Sync + 'static,
) -> ControlClient {
    let answer: Answer = Arc::new(answer);
    let service = tower::service_fn(move |request: Request<Body>| {
        let answer = Arc::clone(&answer);
        async move {
            let (parts, body) = request.into_parts();
            let body = body.collect_bytes().await?;
            let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let target = parts.uri.path_and_query().unwrap().as_str().to_owned();
            let (status, text) = answer(&parts.method, &target, &body);
            Ok::<_, tower::BoxError>(
                Response::builder()
                    .status(status)
                    .body(Body::from(text.into_bytes()))?,
            )
        }
    });
    ControlClient::for_test(
        Client::new(service, "default"),
        Config::new("https://kubernetes.example".parse().unwrap()),
        "kubecove",
    )
}

fn user(subject: &str, version: &str) -> Value {
    json!({
        "apiVersion": "kubecove.io/v1alpha1", "kind": "User",
        "metadata": {
            "name": user_object_name("i", subject), "uid": format!("uid-{subject}"),
            "resourceVersion": version,
        },
        "spec": { "issuer": "i", "subject": subject },
    })
}

pub(super) fn status(code: u16, reason: &str) -> (u16, String) {
    (
        code,
        json!({
            "kind": "Status", "apiVersion": "v1", "status": "Failure",
            "message": reason, "reason": reason, "code": code,
        })
        .to_string(),
    )
}

#[tokio::test]
async fn lists_every_page_of_users_in_its_own_namespace() {
    let control = client(|method, target, _| {
        assert_eq!(method, Method::GET);
        assert!(target.starts_with("/apis/kubecove.io/v1alpha1/namespaces/kubecove/users?"));
        let second = target.contains("continue=next");
        let items = if second { ["b"] } else { ["a"] };
        let token = if second { "" } else { "next" };
        (
            200,
            json!({
                "kind": "UserList", "apiVersion": "kubecove.io/v1alpha1",
                "metadata": { "resourceVersion": "7", "continue": token },
                "items": items.map(|subject| user(subject, "3")),
            })
            .to_string(),
        )
    });
    let (users, version) = control.list_users().await.unwrap();
    assert_eq!(
        users
            .iter()
            .map(|user| user.subject.as_str())
            .collect::<Vec<_>>(),
        ["a", "b"]
    );
    assert_eq!(version, "7");
}

#[tokio::test]
async fn a_watch_reports_changes_deletions_and_unreadable_objects() {
    let control = client(|_, target, _| {
        assert!(target.contains("watch=true") && target.contains("resourceVersion=7"));
        let mut broken = user("b", "9");
        broken["spec"] = json!({});
        let lines = [
            json!({"type": "ADDED", "object": user("a", "8")}),
            json!({"type": "MODIFIED", "object": broken}),
            json!({"type": "DELETED", "object": user("a", "10")}),
        ];
        (200, lines.map(|line| format!("{line}\n")).concat())
    });
    let mut seen = Vec::new();
    let version = control
        .watch_users("7".into(), |event| {
            seen.push(match event {
                UserEvent::Changed(user) => format!("changed {}", user.subject),
                UserEvent::Deleted { name, version } => format!("deleted {name} {version:?}"),
                UserEvent::Alive => "alive".into(),
            });
        })
        .await
        .unwrap();
    assert_eq!(
        seen,
        [
            "alive".to_owned(),
            "changed a".to_owned(),
            format!("deleted {} Some(\"9\")", user_object_name("i", "b")),
            format!("deleted {} Some(\"10\")", user_object_name("i", "a")),
        ]
    );
    assert_eq!(version, "10");

    let expired = client(|_, _, _| {
        let status: Value = serde_json::from_str(&status(410, "Expired").1).unwrap();
        (
            200,
            format!("{}\n", json!({"type": "ERROR", "object": status})),
        )
    });
    assert!(expired.watch_users("7".into(), |_| {}).await.is_err());
}

#[tokio::test]
async fn creation_sends_only_the_identity_and_adopts_an_existing_object() {
    let created = Arc::new(Mutex::new(Value::Null));
    let sent = Arc::clone(&created);
    let control = client(move |method, _, body| {
        if method == Method::POST {
            *sent.lock().unwrap() = body["spec"].clone();
            status(409, "AlreadyExists")
        } else {
            (200, user("a", "4").to_string())
        }
    });
    let record = control.create_user("i", "a").await.unwrap();
    assert_eq!(record.uid, "uid-a");
    assert_eq!(
        *created.lock().unwrap(),
        json!({"issuer": "i", "subject": "a"}),
        "the admission policy allows nothing else"
    );
    let denied = client(|_, _, _| status(403, "Forbidden"));
    assert!(denied.create_user("i", "a").await.is_err());
}

#[tokio::test]
async fn sign_ins_are_recorded_in_the_status_only() {
    let control = client(|method, target, body| {
        assert_eq!(method, Method::PATCH);
        assert!(target.contains("/status?"));
        assert_eq!(
            *body,
            json!({"status": {"displayName": "Anna", "lastSignInTime": "1970-01-01T00:01:40Z"}})
        );
        (200, user("a", "4").to_string())
    });
    control
        .record_sign_in("u-1", Some("Anna"), Some(100))
        .await
        .unwrap();
}

/// Answers access reviews with `allowed`, and rules reviews with `verbs`.
fn account(
    allowed: impl Fn(&Value) -> bool + Send + Sync + 'static,
    verbs: &'static [&'static str],
) -> ControlClient {
    client(move |_, target, body| {
        let answer = if target.contains("selfsubjectrulesreviews") {
            json!({
                "kind": "SelfSubjectRulesReview", "apiVersion": "authorization.k8s.io/v1",
                "spec": {},
                "status": {
                    "incomplete": false, "nonResourceRules": [],
                    "resourceRules": [{ "verbs": verbs, "resources": ["users"] }],
                },
            })
        } else {
            json!({
                "kind": "SelfSubjectAccessReview", "apiVersion": "authorization.k8s.io/v1",
                "spec": {},
                "status": { "allowed": allowed(&body["spec"]["resourceAttributes"]) },
            })
        };
        (201, answer.to_string())
    })
}

async fn violation(control: ControlClient, read_only: Option<ReadOnlyCap>) -> String {
    let check = SelfCheck {
        allowed_groups: None,
        read_only,
        registered: false,
    };
    match control.self_check(&check).await {
        Err(SelfCheckError::Violation(message)) => message,
        other => panic!("expected a violation, got {other:?}"),
    }
}

#[tokio::test]
async fn the_server_account_must_not_read_workloads() {
    for resource in ["pods", "configmaps", "secrets"] {
        let control = account(move |review| review["resource"] == resource, &[]);
        assert!(violation(control, None).await.contains(resource));
    }
}

#[tokio::test]
async fn read_only_mode_refuses_any_way_around_the_cap() {
    let cap = || Some(ReadOnlyCap::default());
    let legacy = account(|review| review["verb"] == "impersonate", &[]);
    assert!(violation(legacy, cap()).await.contains("unconstrained"));
    // A grant for one named group shows up only in the rules list.
    for verbs in [&["impersonate"][..], &["*"]] {
        let named = account(|_| false, verbs);
        assert!(violation(named, cap()).await.contains("unconstrained"));
    }
    for (resource, subresource) in [
        ("secrets", None),
        ("pods", Some("exec")),
        ("nodes", Some("proxy")),
        ("deployments", None),
    ] {
        let control = account(
            move |review| {
                review["verb"]
                    .as_str()
                    .unwrap()
                    .starts_with("impersonate-on:user-info:")
                    && review["resource"] == resource
                    && review["subresource"].as_str() == subresource
            },
            &[],
        );
        let message = violation(control, cap()).await;
        assert!(message.contains(resource), "{message}");
    }
}

#[tokio::test]
async fn an_unanswered_review_is_not_a_passed_one() {
    let control = client(|_, _, _| status(500, "InternalError"));
    assert!(matches!(
        control.self_check(&SelfCheck::default()).await,
        Err(SelfCheckError::Unavailable(_))
    ));
}
