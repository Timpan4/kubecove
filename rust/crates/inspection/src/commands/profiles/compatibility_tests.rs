use super::compatibility::{MAX_NAMESPACES, check};
use super::definition::{Profile, bundled};
use crate::models::{ProfileCompatibility, ProfileReadState, ProfileSupport};
use kube::Client;
use kube::client::Body;
use serde_json::{Value, json};
use std::convert::Infallible;

const REVIEWS: &str = "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews";

const KEDA: &[(&str, &[&str])] = &[
    (
        "keda.sh/v1alpha1",
        &[
            "scaledobjects",
            "triggerauthentications",
            "clustertriggerauthentications",
        ],
    ),
    ("apps/v1", &["deployments", "statefulsets"]),
    ("autoscaling/v2", &["horizontalpodautoscalers"]),
];
const CERT_MANAGER: &[(&str, &[&str])] = &[(
    "cert-manager.io/v1",
    &[
        "certificates",
        "issuers",
        "clusterissuers",
        "certificaterequests",
    ],
)];

/// Serves discovery for `served`, as `group/version` and plurals, and answers each access review
/// with `allow(verb, plural, namespace)`. Any other request fails the test, so a check that reads
/// an object is caught.
fn client(
    served: &'static [(&'static str, &'static [&'static str])],
    allow: fn(&str, &str, &str) -> Value,
) -> Client {
    let service = tower::service_fn(move |request: http::Request<Body>| async move {
        let path = request.uri().path().to_string();
        let body = if path == REVIEWS {
            let bytes = request.into_body().collect_bytes().await.unwrap();
            let review: Value = serde_json::from_slice(&bytes).unwrap();
            let asked = &review["spec"]["resourceAttributes"];
            let text = |key: &str| asked[key].as_str().unwrap_or_default();
            json!({
                "kind": "SelfSubjectAccessReview", "apiVersion": "authorization.k8s.io/v1",
                "metadata": {}, "spec": {},
                "status": allow(text("verb"), text("resource"), text("namespace")),
            })
        } else if path == "/apis" {
            let groups: Vec<_> = served
                .iter()
                .map(|(group_version, _)| {
                    let (name, version) = group_version.split_once('/').unwrap();
                    json!({"name": name, "versions": [
                        {"groupVersion": group_version, "version": version},
                    ]})
                })
                .collect();
            json!({"kind": "APIGroupList", "apiVersion": "v1", "groups": groups})
        } else {
            let known = served
                .iter()
                .find(|(group_version, _)| path == format!("/apis/{group_version}"));
            if let Some((group_version, plurals)) = known {
                let resources: Vec<_> = plurals
                    .iter()
                    .map(|plural| {
                        json!({
                            "name": plural, "singularName": "", "namespaced": true,
                            "kind": "Any", "verbs": ["get", "list"],
                        })
                    })
                    .collect();
                json!({
                    "kind": "APIResourceList", "apiVersion": "v1",
                    "groupVersion": group_version, "resources": resources,
                })
            } else {
                assert!(!path.contains("/namespaces/"), "read {path}");
                json!({
                    "kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
                    "message": "no", "reason": "NotFound", "code": 404,
                })
            }
        };
        let code = body["code"].as_u64().unwrap_or(200);
        let response = http::Response::builder()
            .status(u16::try_from(code).unwrap())
            .header(http::header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        Ok::<_, Infallible>(response)
    });
    Client::new(service, "default")
}

fn profile(id: &str) -> &'static Profile {
    bundled().iter().find(|own| own.id == id).unwrap()
}

fn allowed(_: &str, _: &str, _: &str) -> Value {
    json!({"allowed": true})
}

fn read<'a>(
    checked: &'a ProfileCompatibility,
    permission: &str,
) -> (ProfileReadState, Option<&'a str>) {
    let found = checked
        .reads
        .iter()
        .find(|own| own.permission == permission);
    let found = found.unwrap_or_else(|| panic!("no {permission} in {checked:?}"));
    (found.state, found.message.as_deref())
}

// Failure modes: a missing CRD and a changed version read the same, or either one is offered as
// working because the group exists.
#[tokio::test]
async fn a_missing_crd_and_an_uncovered_version_are_told_apart() {
    let keda = profile("keda-scaledobject");
    let absent = check(
        &client(&[("apps/v1", &["deployments"])], allowed),
        "prod",
        keda,
        &[],
    )
    .await
    .unwrap();
    assert_eq!(absent.support, ProfileSupport::NotServed);
    assert_eq!(absent.reads.len(), 0);

    // The group is there for another kind.
    let other = check(
        &client(&[("keda.sh/v1alpha1", &["scaledjobs"])], allowed),
        "prod",
        keda,
        &[],
    )
    .await
    .unwrap();
    assert_eq!(other.support, ProfileSupport::NotServed);

    let changed = check(
        &client(&[("keda.sh/v2", &["scaledobjects"])], allowed),
        "prod",
        keda,
        &[],
    )
    .await
    .unwrap();
    assert_eq!(changed.support, ProfileSupport::VersionMismatch);
    assert_eq!(changed.served_versions, ["keda.sh/v2"]);
    assert_eq!(
        changed.summary,
        "Shows the generic view: this profile covers keda.sh/v1alpha1, and the cluster serves keda.sh/v2."
    );
}

// Failure modes: a denied Secret read or a denial in one of several namespaces is not named, a
// review that failed reads as a denial or as allowed.
#[tokio::test]
async fn each_required_read_is_reviewed_in_every_namespace_of_the_scope() {
    fn some(verb: &str, plural: &str, namespace: &str) -> Value {
        match (verb, plural, namespace) {
            ("get", "secrets", "shop") => json!({"allowed": false}),
            ("list", "certificaterequests", _) => {
                json!({"allowed": false, "evaluationError": "webhook down"})
            }
            // A cluster-scoped kind is reviewed without a namespace.
            ("get", "clusterissuers", "") => json!({"allowed": true}),
            ("get", "clusterissuers", _) => json!({"allowed": false}),
            _ => json!({"allowed": true}),
        }
    }
    let scope = ["shop".to_string(), "todo".to_string()];
    let checked = check(
        &client(CERT_MANAGER, some),
        "prod",
        profile("cert-manager-certificate"),
        &scope,
    )
    .await
    .unwrap();
    assert_eq!(checked.support, ProfileSupport::Partial);
    let permissions: Vec<_> = checked
        .reads
        .iter()
        .map(|own| own.permission.as_str())
        .collect();
    assert_eq!(
        permissions,
        [
            "get certificates.cert-manager.io",
            "list certificates.cert-manager.io",
            "get issuers.cert-manager.io",
            "get clusterissuers.cert-manager.io",
            "get secrets",
            "list certificaterequests.cert-manager.io",
        ]
    );
    assert_eq!(
        read(&checked, "get secrets"),
        (ProfileReadState::Denied, Some("no permission in shop"))
    );
    assert_eq!(
        read(&checked, "list certificaterequests.cert-manager.io"),
        (
            ProfileReadState::Unknown,
            Some("the permission could not be checked in shop, todo")
        )
    );
    assert_eq!(
        read(&checked, "get clusterissuers.cert-manager.io").0,
        ProfileReadState::Allowed
    );
}

#[tokio::test]
async fn a_kind_the_cluster_lacks_does_not_count_and_a_long_scope_is_cut_short() {
    let keda = profile("keda-scaledobject");
    let checked = check(&client(KEDA, allowed), "prod", keda, &[])
        .await
        .unwrap();
    assert_eq!(
        read(&checked, "get rollouts.argoproj.io").0,
        ProfileReadState::NotServed
    );
    assert_eq!(checked.support, ProfileSupport::Ready);

    let many: Vec<_> = (0..=MAX_NAMESPACES)
        .map(|own| format!("ns-{own}"))
        .collect();
    let checked = check(&client(KEDA, allowed), "prod", keda, &many)
        .await
        .unwrap();
    assert_eq!(checked.notes.len(), 1);
}

#[tokio::test]
async fn a_profile_whose_own_kind_cannot_be_read_says_that_the_generic_view_stays() {
    fn denied(_: &str, _: &str, _: &str) -> Value {
        json!({"allowed": false})
    }
    let checked = check(
        &client(&[("keda.sh/v1alpha1", &["scaledobjects"])], denied),
        "prod",
        profile("keda-scaledobject"),
        &[],
    )
    .await
    .unwrap();
    assert_eq!(checked.support, ProfileSupport::Partial);
    assert!(checked.summary.starts_with("Shows the generic view"));
    assert_eq!(
        read(&checked, "get scaledobjects.keda.sh"),
        (ProfileReadState::Denied, Some("no cluster-wide permission"))
    );
}
