use super::evidence::differences;
use super::*;
use crate::commands::FixedClusterAccess;
use crate::models::{AccessEvidence as Evidence, AccessField as Field, RbacAccessReviewOutcome};
use http::{Method, Request, Response, StatusCode};
use k8s_openapi::api::rbac::v1::PolicyRule;
use kube::Client;
use kube::client::Body;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// Responses by path. A path that is not listed answers 403, like a missing grant. Null is a 404.
type Cluster = BTreeMap<&'static str, Value>;

const IDENTITY: &str = "/apis/authentication.k8s.io/v1/selfsubjectreviews";
const DECISION: &str = "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews";
const BINDINGS: &str = "/apis/rbac.authorization.k8s.io/v1/namespaces/shop/rolebindings";
const OTHER_BINDINGS: &str = "/apis/rbac.authorization.k8s.io/v1/rolebindings";
const CLUSTER_BINDINGS: &str = "/apis/rbac.authorization.k8s.io/v1/clusterrolebindings";
const ROLES: &str = "/apis/rbac.authorization.k8s.io/v1/namespaces/shop/roles";
const OTHER_ROLES: &str = "/apis/rbac.authorization.k8s.io/v1/roles";
const CLUSTER_ROLES: &str = "/apis/rbac.authorization.k8s.io/v1/clusterroles";

async fn run(cluster: Cluster, target: RbacAccessReviewTarget) -> (AccessExplanation, Vec<String>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let service = tower::service_fn(move |request: Request<Body>| {
        let path = request.uri().path();
        // The two self reviews are the only writes, and neither is stored.
        let review = path == IDENTITY || path == DECISION;
        let method = if review { Method::POST } else { Method::GET };
        assert_eq!(request.method(), method, "{path}");
        log.lock().unwrap().push(request.uri().to_string());
        let found = cluster.get(path).cloned();
        let status = match &found {
            Some(Value::Null) => StatusCode::NOT_FOUND,
            Some(_) => StatusCode::OK,
            None => StatusCode::FORBIDDEN,
        };
        let body = found.filter(|body| !body.is_null()).unwrap_or_else(|| {
            json!({"status": "Failure", "message": "refused", "reason": "x", "code": status.as_u16()})
        });
        async move {
            let mut response = Response::new(Body::from(body.to_string().into_bytes()));
            *response.status_mut() = status;
            Ok::<_, std::convert::Infallible>(response)
        }
    });
    let result = FixedClusterAccess::new(Client::new(service, "default"))
        .scope()
        .run(async {
            let client = ClusterAccess::resolve(None)?.read_client("test").await?;
            let mut reads = Reads {
                client,
                cluster: "test".into(),
                namespace: namespace_of(&target).unwrap_or_default().to_string(),
                gaps: Vec::new(),
            };
            Box::pin(explain(&mut reads, target)).await
        })
        .await;
    let seen = seen.lock().unwrap().clone();
    (result.unwrap(), seen)
}

fn list(items: Value) -> Value {
    json!({"apiVersion": "v1", "kind": "List", "metadata": {}, "items": items})
}

fn who(username: &str) -> Value {
    json!({
        "apiVersion": "authentication.k8s.io/v1", "kind": "SelfSubjectReview", "metadata": {},
        "status": {"userInfo": {"username": username, "groups": ["team"]}}
    })
}

fn decided(allowed: bool) -> Value {
    json!({
        "apiVersion": "authorization.k8s.io/v1", "kind": "SelfSubjectAccessReview", "metadata": {},
        "spec": {}, "status": {"allowed": allowed}
    })
}

fn binding(name: &str, namespace: Option<&str>, role: (&str, &str), subject: Value) -> Value {
    json!({
        "metadata": {"name": name, "namespace": namespace, "uid": name},
        "roleRef": {"apiGroup": "rbac.authorization.k8s.io", "kind": role.0, "name": role.1},
        "subjects": [subject]
    })
}

fn role(name: &str, namespace: Option<&str>, group: &str, resource: &str, verbs: &[&str]) -> Value {
    json!({
        "metadata": {"name": name, "namespace": namespace, "uid": name},
        "rules": [{"apiGroups": [group], "resources": [resource], "verbs": verbs}]
    })
}

fn group(name: &str) -> Value {
    json!({"kind": "Group", "name": name})
}

fn delete_pods() -> RbacAccessReviewTarget {
    RbacAccessReviewTarget::Resource {
        verb: "delete".into(),
        resource: "pods".into(),
        api_group: String::new(),
        namespace: Some("shop".into()),
        subresource: None,
        name: None,
    }
}

/// `dev` in `team` may read Pods here and edit them only in `lab`.
fn cluster() -> Cluster {
    let shop = Some("shop");
    Cluster::from([
        (IDENTITY, who("dev")),
        (DECISION, decided(false)),
        (
            BINDINGS,
            list(json!([
                binding("readers", shop, ("Role", "pod-reader"), group("team")),
                binding(
                    "deployers",
                    shop,
                    ("Role", "deploy-reader"),
                    json!({"kind": "User", "name": "dev"})
                ),
                binding("others", shop, ("ClusterRole", "edit"), group("ops")),
            ])),
        ),
        (
            OTHER_BINDINGS,
            list(json!([binding(
                "lab-edit",
                Some("lab"),
                ("ClusterRole", "edit"),
                group("team")
            )])),
        ),
        (CLUSTER_BINDINGS, list(json!([]))),
        (
            ROLES,
            list(json!([
                role("pod-reader", shop, "", "pods", &["get", "list"]),
                role("deploy-reader", shop, "apps", "deployments", &["get"]),
            ])),
        ),
        (OTHER_ROLES, list(json!([]))),
        (
            CLUSTER_ROLES,
            list(json!([
                role("admin", None, "*", "*", &["*"]),
                role("edit", None, "", "pods", &["get", "delete"]),
            ])),
        ),
    ])
}

/// Binding, evidence and the fields that differ.
fn rows(explanation: &AccessExplanation) -> Vec<(&str, Evidence, Vec<Field>)> {
    let bindings = explanation.bindings.iter();
    bindings
        .map(|item| {
            let fields = item.differences.iter().map(|item| item.field).collect();
            (item.binding.name.as_str(), item.evidence, fields)
        })
        .collect()
}

#[tokio::test]
async fn a_denied_operation_shows_the_bindings_that_come_close_and_what_differs() {
    let (explanation, seen) = run(cluster(), delete_pods()).await;
    // The Deployment role shares nothing with the operation, and `others` names another group.
    assert_eq!(
        rows(&explanation),
        [
            ("lab-edit", Evidence::Nearly, vec![Field::Namespace]),
            ("readers", Evidence::Nearly, vec![Field::Verb]),
        ]
    );
    let verb = &explanation.bindings[1].differences[0];
    assert_eq!((verb.wanted.as_str(), verb.allowed.len()), ("delete", 2));
    assert_eq!(
        explanation.summary,
        "Kubernetes does not allow this now, and no observed binding matches it. 2 come close."
    );
    let roles: Vec<_> = explanation
        .unbound_roles
        .iter()
        .map(|item| item.role.name.as_str())
        .collect();
    assert_eq!(roles, ["edit", "admin"], "the narrower role comes first");
    assert_eq!(explanation.gaps, []);
    let others = seen
        .iter()
        .find(|uri| uri.starts_with(&format!("{OTHER_BINDINGS}?")));
    assert!(
        others.unwrap().contains("metadata.namespace%21%3Dshop"),
        "{others:?}"
    );
}

#[tokio::test]
async fn a_matching_binding_never_overrides_the_decision() {
    let mut cluster = cluster();
    cluster.insert(IDENTITY, who("system:serviceaccount:shop:builder"));
    // A ServiceAccount subject without a namespace is one of the binding's namespace.
    let subject = json!({"kind": "ServiceAccount", "name": "builder"});
    let bound = binding("builder", Some("shop"), ("ClusterRole", "edit"), subject);
    cluster.insert(BINDINGS, list(json!([bound])));
    cluster.insert(OTHER_BINDINGS, list(json!([])));
    let (denied, _) = run(cluster.clone(), delete_pods()).await;
    assert_eq!(rows(&denied), [("builder", Evidence::Matches, vec![])]);
    assert_eq!(
        denied.decision.unwrap().outcome,
        RbacAccessReviewOutcome::NoOpinion
    );
    assert!(
        denied.summary.starts_with(
            "Kubernetes does not allow this now, although 1 observed binding matches it."
        ),
        "{}",
        denied.summary
    );

    cluster.insert(DECISION, decided(true));
    let (allowed, _) = run(cluster, delete_pods()).await;
    assert_eq!(
        allowed.summary,
        "Kubernetes allows this now, and 1 observed binding matches it."
    );
}

#[tokio::test]
async fn unreadable_rbac_is_a_gap_and_not_an_absent_grant() {
    let denied = Cluster::from([(IDENTITY, who("dev")), (DECISION, decided(false))]);
    let (explanation, _) = run(denied, delete_pods()).await;
    assert!(explanation.decision.is_some() && explanation.bindings.is_empty());
    assert_eq!(explanation.gaps.len(), 6);
    let reasons = explanation.gaps.iter().map(|gap| gap.reason);
    assert!(reasons.eq([DeliveryGapReason::Denied; 6]));
    assert_eq!(
        explanation.summary,
        "Kubernetes does not allow this now. No observed binding explains why, because some RBAC objects were not read."
    );

    // A role in a list that was denied is unknown. One absent from a list that was read is gone.
    let mut roles = cluster();
    roles.remove(CLUSTER_ROLES);
    let named = |kind| binding(kind, Some("shop"), (kind, "absent"), group("team"));
    roles.insert(BINDINGS, list(json!([named("Role"), named("ClusterRole")])));
    roles.insert(OTHER_BINDINGS, list(json!([])));
    let (explanation, _) = run(roles, delete_pods()).await;
    assert_eq!(
        rows(&explanation),
        [
            ("ClusterRole", Evidence::RoleUnreadable, vec![]),
            ("Role", Evidence::RoleMissing, vec![]),
        ]
    );
}

/// Each matching role with the reasons why its binding is unknown.
fn unbound(explanation: &AccessExplanation) -> Vec<(&str, Vec<&str>)> {
    let roles = explanation.unbound_roles.iter();
    roles
        .map(|item| {
            let gaps = item.binding_gaps.iter().map(|gap| gap.message.as_str());
            (item.role.name.as_str(), gaps.collect())
        })
        .collect()
}

/// `cluster()` with a Role that matches the operation next to the two `ClusterRole`s that do.
fn matching_roles() -> Cluster {
    let mut cluster = cluster();
    let cleaner = role("cleaner", Some("shop"), "", "pods", &["delete"]);
    cluster.insert(ROLES, list(json!([cleaner])));
    cluster
}

#[tokio::test]
async fn a_role_is_unbound_only_when_its_binding_lists_were_read_completely() {
    let (complete, _) = run(matching_roles(), delete_pods()).await;
    assert_eq!(
        unbound(&complete),
        [("edit", vec![]), ("cleaner", vec![]), ("admin", vec![])]
    );

    // Bindings in other namespaces cannot grant anything here.
    let mut elsewhere = matching_roles();
    elsewhere.remove(OTHER_BINDINGS);
    let (elsewhere, _) = run(elsewhere, delete_pods()).await;
    assert_eq!(elsewhere.gaps.len(), 1);
    assert_eq!(unbound(&elsewhere), unbound(&complete));
}

#[tokio::test]
async fn denied_binding_lists_leave_the_binding_of_a_role_unknown() {
    // Access through the ClusterRoleBinding that cannot be read.
    let mut denied = matching_roles();
    denied.remove(CLUSTER_BINDINGS);
    denied.insert(DECISION, decided(true));
    let (explanation, _) = run(denied.clone(), delete_pods()).await;
    let cluster_wide = "ClusterRoleBindings: you have no permission.";
    assert_eq!(
        unbound(&explanation),
        [
            ("edit", vec![cluster_wide]),
            ("cleaner", vec![]),
            ("admin", vec![cluster_wide]),
        ]
    );

    denied.remove(BINDINGS);
    let (explanation, _) = run(denied, delete_pods()).await;
    let here = "RoleBindings in shop: you have no permission.";
    assert_eq!(
        unbound(&explanation),
        [
            ("edit", vec![here, cluster_wide]),
            ("cleaner", vec![here]),
            ("admin", vec![here, cluster_wide]),
        ]
    );
}

#[tokio::test]
async fn a_truncated_binding_list_leaves_the_binding_of_a_role_unknown() {
    let mut truncated = matching_roles();
    let other = binding("others", None, ("ClusterRole", "edit"), group("ops"));
    let mut page = list(json!(vec![other; MAX_OBJECTS]));
    page["metadata"]["continue"] = json!("more");
    truncated.insert(CLUSTER_BINDINGS, page);
    let (explanation, _) = run(truncated, delete_pods()).await;
    let cut = "ClusterRoleBindings: only the first 10000 were read.";
    assert_eq!(
        unbound(&explanation),
        [
            ("edit", vec![cut]),
            ("cleaner", vec![]),
            ("admin", vec![cut]),
        ]
    );
}

#[tokio::test]
async fn a_failed_review_leaves_no_decision_and_no_identity_leaves_no_bindings() {
    let mut failed = cluster();
    failed.remove(DECISION);
    let (explanation, _) = run(failed, delete_pods()).await;
    assert_eq!(explanation.decision, None);
    assert_eq!(explanation.bindings.len(), 2);
    assert_eq!(
        explanation.summary,
        "Kubernetes gave no decision. The bindings below do not replace one."
    );

    let mut unnamed = cluster();
    unnamed.insert(IDENTITY, Value::Null);
    let (explanation, seen) = run(unnamed, delete_pods()).await;
    assert!(explanation.identity.is_none() && explanation.unbound_roles.is_empty());
    assert_eq!(explanation.gaps[0].reason, DeliveryGapReason::NotReported);
    assert_eq!(seen.len(), 2, "RBAC is not read for an unknown user");
}

#[test]
fn rules_match_as_the_rbac_authorizer_matches_them() {
    let resource = |resource: &str, subresource: Option<&str>, name: Option<&str>| {
        RbacAccessReviewTarget::Resource {
            verb: "get".into(),
            resource: resource.into(),
            api_group: "apps".into(),
            namespace: Some("shop".into()),
            subresource: subresource.map(Into::into),
            name: name.map(Into::into),
        }
    };
    let url = |url: &str| RbacAccessReviewTarget::NonResource {
        verb: "get".into(),
        non_resource_url: url.into(),
    };
    let resources = |resources: &[&str], names: &[&str]| json!({"verbs": ["get"], "apiGroups": ["apps"], "resources": resources, "resourceNames": names});
    let urls = |url: &str| json!({"verbs": ["*"], "nonResourceURLs": [url]});
    let web = Some("web");
    let scale = Some("scale");
    let cases = [
        (
            resources(&["deployments"], &[]),
            resource("deployments", None, web),
            Some(vec![]),
        ),
        // A grant on a resource does not cover its subresources, and the reverse.
        (
            resources(&["deployments"], &[]),
            resource("deployments", scale, web),
            Some(vec![Field::Resource]),
        ),
        (
            resources(&["deployments/scale"], &[]),
            resource("deployments", None, web),
            Some(vec![Field::Resource]),
        ),
        (
            resources(&["*/scale"], &[]),
            resource("deployments", scale, web),
            Some(vec![]),
        ),
        (
            resources(&["*"], &[]),
            resource("deployments", scale, web),
            Some(vec![]),
        ),
        // A rule with names covers neither another name nor an operation without one.
        (
            resources(&["deployments"], &["web"]),
            resource("deployments", None, web),
            Some(vec![]),
        ),
        (
            resources(&["deployments"], &["web"]),
            resource("deployments", None, None),
            Some(vec![Field::ResourceName]),
        ),
        (
            resources(&["deployments"], &["*"]),
            resource("deployments", None, web),
            Some(vec![Field::ResourceName]),
        ),
        (urls("/healthz/*"), url("/healthz/ready"), Some(vec![])),
        (
            urls("/healthz"),
            url("/healthz/ready"),
            Some(vec![Field::NonResourceUrl]),
        ),
        (urls("*"), resource("deployments", None, None), None),
        (resources(&["*"], &[]), url("/healthz"), None),
    ];
    for (rule, target, expected) in cases {
        let parsed: PolicyRule = serde_json::from_value(rule.clone()).unwrap();
        let found = differences(&parsed, &target);
        let fields = found.map(|found| found.iter().map(|item| item.field).collect::<Vec<_>>());
        assert_eq!(fields, expected, "{rule} for {target:?}");
    }
}
