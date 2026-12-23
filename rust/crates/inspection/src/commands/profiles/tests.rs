use super::*;
use crate::models::{ProfileLinkState, ProfileTone};
use kube::client::Body;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::convert::Infallible;

const KEDA: &str = include_str!("data/keda-scaledobject.json");
const SCALED: &str = "/apis/keda.sh/v1alpha1/namespaces/shop/scaledobjects";
const CERTS: &str = "/apis/cert-manager.io/v1/namespaces/shop/certificates";
const REQUESTS: &str = "/apis/cert-manager.io/v1/namespaces/shop/certificaterequests";
const DEPLOYMENT: &str = "/apis/apps/v1/namespaces/shop/deployments/web";
const HPA: &str = "/apis/autoscaling/v2/namespaces/shop/horizontalpodautoscalers/keda-hpa-web";

type Cluster = BTreeMap<String, Value>;

/// Answers each path with its body. A Secret is only served as metadata, and a path without a
/// body is a kind that the cluster does not serve.
fn client(cluster: Cluster) -> Client {
    let service = tower::service_fn(move |request: http::Request<Body>| {
        let accept = request.headers().get(http::header::ACCEPT);
        let metadata_only = accept
            .and_then(|accept| accept.to_str().ok())
            .is_some_and(|accept| accept.contains("PartialObjectMetadata"));
        let path = request.uri().path();
        assert!(metadata_only || !path.contains("/secrets"), "read {path}");
        let body = cluster
            .get(path)
            .cloned()
            .unwrap_or_else(|| status(404, "NotFound", ""));
        let code = body["code"].as_u64().unwrap_or(200);
        let response = http::Response::builder()
            .status(u16::try_from(code).unwrap())
            .header(http::header::CONTENT_TYPE, "application/json")
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        std::future::ready(Ok::<_, Infallible>(response))
    });
    Client::new(service, "default")
}

fn status(code: u16, reason: &str, name: &str) -> Value {
    json!({
        "kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
        "message": reason, "reason": reason, "code": code, "details": {"name": name},
    })
}

fn object(name: &str, created: &str, owner: Option<&str>, rest: Value) -> Value {
    let owners = owner.map(|uid| {
        json!([{"apiVersion": "v1", "kind": "Owner", "name": "web", "uid": uid, "controller": true}])
    });
    let mut object = json!({
        "metadata": {
            "name": name, "namespace": "shop", "uid": format!("{name}-uid"),
            "creationTimestamp": created, "ownerReferences": owners, "generation": 3,
        },
    });
    object
        .as_object_mut()
        .unwrap()
        .extend(rest.as_object().unwrap().clone());
    object
}

fn list(items: Vec<Value>, more: &str) -> Value {
    json!({"metadata": {"continue": more}, "items": items})
}

fn scaled_object() -> Value {
    object(
        "web",
        "2026-01-01T00:00:00Z",
        None,
        json!({
            "spec": {
                "scaleTargetRef": {"name": "web"},
                "maxReplicaCount": 12,
                "triggers": [
                    {"type": "rabbitmq", "metadata": {"host": "amqp://user:hunter2@mq"}, "authenticationRef": {"name": "mq"}},
                    {"type": "rabbitmq", "metadata": {"host": "amqp://user:hunter2@mq"}, "authenticationRef": {"name": "mq", "kind": "TriggerAuthentication"}},
                    {"type": "cron", "authenticationRef": {"name": "shared", "kind": "ClusterTriggerAuthentication"}}
                ]
            },
            "status": {
                "hpaName": "keda-hpa-web",
                "conditions": [
                    {"type": "Ready", "status": "True", "reason": "ScaledObjectReady", "message": "ok"},
                    {"type": "Fallback", "status": "True"},
                    {"type": "Paused", "status": "Unknown"}
                ]
            }
        }),
    )
}

fn certificate(rest: Value) -> Value {
    let mut spec = json!({
        "secretName": "web-tls", "dnsNames": ["web.example.test", "www.example.test"],
        "issuerRef": {"name": "letsencrypt", "kind": "ClusterIssuer"},
    });
    spec.as_object_mut()
        .unwrap()
        .extend(rest.as_object().unwrap().clone());
    object(
        "web-cert",
        "2026-01-01T00:00:00Z",
        None,
        json!({
            "spec": spec,
            "status": {
                "notAfter": "2026-04-01T00:00:00Z",
                "conditions": [{"type": "Ready", "status": "False", "observedGeneration": 2}]
            }
        }),
    )
}

fn deployment(created: &str) -> Value {
    object(
        "web",
        created,
        None,
        json!({"spec": {"template": {"spec": {
            "initContainers": [{"name": "setup", "volumeMounts": [{"name": "all"}]}],
            "containers": [{"name": "web", "volumeMounts": [{"name": "config"}]}],
            "volumes": [
                {"name": "config", "configMap": {"name": "web"}},
                {"name": "all", "projected": {"sources": [{"secret": {"name": "web-tls"}}]}},
                {"name": "unmounted", "secret": {"secretName": "api-tls"}}
            ]
        }}}}),
    )
}

fn keda_cluster() -> Cluster {
    BTreeMap::from([
        (format!("{SCALED}/web"), scaled_object()),
        (DEPLOYMENT.into(), deployment("2025-12-01T00:00:00Z")),
        (
            HPA.into(),
            object(
                "keda-hpa-web",
                "2026-01-01T00:00:05Z",
                Some("web-uid"),
                json!({}),
            ),
        ),
        (
            "/apis/keda.sh/v1alpha1/namespaces/shop/triggerauthentications/mq".into(),
            object("mq", "2026-01-01T00:00:00Z", None, json!({})),
        ),
        (
            "/apis/keda.sh/v1alpha1/clustertriggerauthentications/shared".into(),
            status(403, "Forbidden", "shared"),
        ),
    ])
}

async fn read(
    cluster: Cluster,
    api_version: &str,
    kind: &str,
    name: &str,
    uid: Option<&str>,
) -> Option<ResourceProfile> {
    let target = ProfileTarget {
        api_version: api_version.into(),
        kind: kind.into(),
        namespace: Some("shop".into()),
        name: name.into(),
        uid: uid.map(str::to_string),
    };
    let client = client(cluster);
    let open = Open {
        client: &client,
        cluster: "prod",
        namespace: "shop",
        target: &target,
    };
    open.read(Plan::of(bundled(), &target)?).await.unwrap()
}

async fn read_scaled(cluster: Cluster) -> ResourceProfile {
    read(cluster, "keda.sh/v1alpha1", "ScaledObject", "web", None)
        .await
        .unwrap()
}

fn link<'a>(profile: &'a ResourceProfile, label: &str) -> (ProfileLinkState, &'a str) {
    let link = profile.links.iter().find(|link| link.label == label);
    let link = link.unwrap_or_else(|| panic!("no {label} in {profile:?}"));
    (link.state, link.message.as_deref().unwrap_or_default())
}

#[test]
fn every_bundled_profile_is_valid() {
    let titles: Vec<_> = bundled().iter().map(|own| own.title.as_str()).collect();
    assert_eq!(titles, ["KEDA ScaledObject", "cert-manager Certificate"]);
}

// Failure modes: a typo in a kind, path or link shows an empty or wrong section instead of the
// generic view, or a path reaches the trigger values that hold connection strings.
#[test]
fn a_profile_with_one_wrong_entry_is_rejected() {
    let reject = |pointer: &str, value: Value, reason: &str| {
        let mut document: Value = serde_json::from_str(KEDA).unwrap();
        *document.pointer_mut(pointer).unwrap() = value;
        let error = Profile::from_json(&document.to_string()).err();
        let error = error.unwrap_or_else(|| panic!("{pointer} accepted"));
        assert!(error.contains(reason), "{pointer}: {error}");
    };
    reject("/fields/2/path", json!(".metadata.host"), "may read");
    reject(
        "/fields/0/path",
        json!(".metadata.annotations.a"),
        "may read",
    );
    reject("/fields/0/path", json!(".data.password"), "may read");
    reject("/fields/0/path", json!(".spec.*"), "not a supported path");
    reject("/fields/0/type", json!("object"), "unknown variant");
    reject("/fields/1/label", json!("Minimum replicas"), "there twice");
    reject("/conditions/0/good", json!("Yes"), "must be True or False");
    reject("/versions", json!([]), "needs a group and a version");
    reject("/versions", json!(["v1/alpha"]), "path segment");
    reject("/kind", json!("scaledObject"), "is not a kind");
    reject("/links/0/createdBefore", json!("HPA"), "no other link");
    reject(
        "/links/0/createdBefore",
        json!("Trigger authentication"),
        "order",
    );
    reject(
        "/links/0/kinds/0/plural",
        json!("deployment"),
        "not a kind KubeCove opens",
    );
    reject(
        "/links/0/kinds/0/apiVersion",
        json!("apps/v2"),
        "not a kind KubeCove opens",
    );
    reject("/links/0/kind", Value::Null, "which kind it names");
    reject("/links/0/kinds", json!([]), "names 1 to");
    reject("/title", json!(" "), "title is empty");
    reject(
        "/links/1",
        json!({"label": "x", "command": "sh"}),
        "unknown field",
    );
}

// Failure modes: trigger values leak, an unset field reads as a number, an authentication shared
// by two triggers shows twice, and a denied or cluster-scoped one shows as missing.
#[tokio::test]
async fn a_scaled_object_shows_its_target_hpa_and_authentications_without_trigger_values() {
    let profile = read_scaled(keda_cluster()).await;

    assert!(!format!("{profile:?}").contains("hunter2"));
    let facts: Vec<(&str, Vec<&str>)> = profile
        .facts
        .iter()
        .map(|fact| {
            let values = fact.values.iter().map(|value| value.text.as_str());
            (fact.label.as_str(), values.collect())
        })
        .collect();
    assert_eq!(
        facts,
        [
            ("Minimum replicas", vec![]),
            ("Maximum replicas", vec!["12"]),
            ("Triggers", vec!["rabbitmq", "rabbitmq", "cron"]),
        ]
    );
    let conditions: Vec<_> = profile
        .conditions
        .iter()
        .map(|own| (own.status.as_deref(), own.tone))
        .collect();
    assert_eq!(
        conditions,
        [
            (Some("True"), ProfileTone::Good),
            (None, ProfileTone::Neutral),
            (Some("True"), ProfileTone::Attention),
            (Some("Unknown"), ProfileTone::Neutral),
        ]
    );
    let links: Vec<_> = profile
        .links
        .iter()
        .map(|link| {
            let object = link.object.as_ref().unwrap();
            (object.kind.as_str(), object.uid.as_deref(), link.state)
        })
        .collect();
    assert_eq!(
        links,
        [
            ("Deployment", Some("web-uid"), ProfileLinkState::Found),
            (
                "HorizontalPodAutoscaler",
                Some("keda-hpa-web-uid"),
                ProfileLinkState::Found
            ),
            (
                "TriggerAuthentication",
                Some("mq-uid"),
                ProfileLinkState::Found
            ),
            (
                "ClusterTriggerAuthentication",
                None,
                ProfileLinkState::Denied
            ),
        ]
    );
}

// Failure modes: a recreated target, a foreign HPA of the same name or an unreadable HPA reads as
// a confirmed match.
#[tokio::test]
async fn a_scale_target_is_confirmed_only_by_the_hpa_the_object_owns() {
    let with = |path: &str, body: Value| {
        let mut cluster = keda_cluster();
        cluster.insert(path.into(), body);
        read_scaled(cluster)
    };

    let recreated = with(DEPLOYMENT, deployment("2026-02-01T00:00:00Z")).await;
    let (state, message) = link(&recreated, "Scale target");
    assert_eq!(state, ProfileLinkState::Replaced);
    assert!(message.contains("HorizontalPodAutoscaler keda-hpa-web"));

    let gone = with(DEPLOYMENT, status(404, "NotFound", "web")).await;
    assert_eq!(
        link(&gone, "Scale target"),
        (ProfileLinkState::Missing, "this Deployment does not exist")
    );

    let foreign = object(
        "keda-hpa-web",
        "2026-01-01T00:00:05Z",
        Some("other"),
        json!({}),
    );
    let foreign = with(HPA, foreign).await;
    assert_eq!(link(&foreign, "Created HPA").0, ProfileLinkState::Unowned);
    assert!(link(&foreign, "Scale target").1.contains("cannot tell"));

    let denied = with(HPA, status(403, "Forbidden", "keda-hpa-web")).await;
    assert_eq!(link(&denied, "Created HPA").0, ProfileLinkState::Denied);
    assert!(link(&denied, "Scale target").1.contains("cannot tell"));

    let mut scaled = scaled_object();
    scaled["spec"]["scaleTargetRef"] =
        json!({"name": "web", "kind": "Pool", "apiVersion": "example.test/v1"});
    scaled["status"]["hpaName"] = Value::Null;
    let other = with(&format!("{SCALED}/web"), scaled).await;
    let (state, message) = link(&other, "Scale target");
    assert_eq!(state, ProfileLinkState::Unsupported);
    assert!(message.starts_with("Pool web (example.test/v1)"));
    assert_eq!(link(&other, "Created HPA").0, ProfileLinkState::NotSet);

    // The cluster has the Deployment, but not under the version that the object names.
    let mut scaled = scaled_object();
    scaled["spec"]["scaleTargetRef"]["apiVersion"] = json!("apps/v1beta1");
    let old = with(&format!("{SCALED}/web"), scaled).await;
    let (state, message) = link(&old, "Scale target");
    assert_eq!(state, ProfileLinkState::Unsupported);
    assert!(message.starts_with("Deployment web (apps/v1beta1)"));
}

// Failure modes: Secret data is requested (the mock refuses it), a request of a deleted
// Certificate with the same name is linked, or an old condition reads as current.
#[tokio::test]
async fn a_certificate_links_its_secret_by_metadata_and_its_newest_own_request() {
    let requests = vec![
        object(
            "web-1",
            "2026-01-01T00:00:00Z",
            Some("web-cert-uid"),
            json!({}),
        ),
        object(
            "web-2",
            "2026-02-01T00:00:00Z",
            Some("web-cert-uid"),
            json!({}),
        ),
        object(
            "web-3",
            "2026-03-01T00:00:00Z",
            Some("earlier-uid"),
            json!({}),
        ),
    ];
    let secret = "/api/v1/namespaces/shop/secrets/web-tls";
    let cluster = |secret_read: Value, requests: Value| {
        let cluster = BTreeMap::from([
            (format!("{CERTS}/web-cert"), certificate(json!({}))),
            (secret.to_string(), secret_read),
            (REQUESTS.to_string(), requests),
        ]);
        read(
            cluster,
            "cert-manager.io/v1",
            "Certificate",
            "web-cert",
            None,
        )
    };
    let mut held = object(
        "web-tls",
        "2026-01-01T00:00:00Z",
        None,
        json!({"data": {"tls.key": "c2VjcmV0"}}),
    );
    held["metadata"]["annotations"] = json!({"note": "c2VjcmV0"});

    let profile = cluster(held, list(requests.clone(), "")).await.unwrap();
    assert!(!format!("{profile:?}").contains("c2VjcmV0"));
    assert!(profile.conditions[0].stale);
    assert_eq!(link(&profile, "Secret").0, ProfileLinkState::Found);
    // The cluster serves no ClusterIssuer here.
    assert_eq!(link(&profile, "Issuer").0, ProfileLinkState::Missing);
    let latest = profile.links.last().unwrap().object.as_ref().unwrap();
    assert_eq!(latest.name, "web-2");

    let denied = cluster(
        status(403, "Forbidden", "web-tls"),
        list(requests[2..].to_vec(), "more"),
    );
    let denied = denied.await.unwrap();
    assert_eq!(
        link(&denied, "Secret"),
        (
            ProfileLinkState::Denied,
            "you have no permission to read this Secret"
        )
    );
    assert_eq!(
        link(&denied, "Latest request").0,
        ProfileLinkState::Unavailable
    );
}

#[tokio::test]
async fn an_object_the_profile_cannot_show_says_why_and_shows_nothing_else() {
    let scaled = format!("{SCALED}/web");
    let mut wrong = scaled_object();
    wrong["spec"]["maxReplicaCount"] = json!("many");
    let mut wrong_name = scaled_object();
    wrong_name["spec"]["scaleTargetRef"]["name"] = json!(7);
    for (version, body, uid, reason) in [
        (
            "v2",
            None,
            None,
            "this profile covers keda.sh/v1alpha1, not keda.sh/v2",
        ),
        (
            "v1alpha1",
            None,
            None,
            "this cluster does not serve keda.sh/v1alpha1 ScaledObject",
        ),
        (
            "v1alpha1",
            Some(status(404, "NotFound", "web")),
            None,
            "this ScaledObject does not exist",
        ),
        (
            "v1alpha1",
            Some(status(403, "Forbidden", "web")),
            None,
            "you have no permission",
        ),
        (
            "v1alpha1",
            Some(wrong),
            None,
            "Maximum replicas does not hold the expected type",
        ),
        (
            "v1alpha1",
            Some(wrong_name),
            None,
            "Scale target does not hold a name",
        ),
        (
            "v1alpha1",
            Some(scaled_object()),
            Some("old-uid"),
            "was replaced",
        ),
    ] {
        let cluster = body
            .map(|body| (scaled.clone(), body))
            .into_iter()
            .collect();
        let version = format!("keda.sh/{version}");
        let profile = read(cluster, &version, "ScaledObject", "web", uid)
            .await
            .unwrap();
        let fallback = profile.fallback.unwrap();
        assert!(fallback.contains(reason), "{fallback}");
        assert!(profile.facts.is_empty() && profile.links.is_empty());
    }
}

// Failure modes: a denied list reads as "nothing scales this", an absent CRD shows an error on
// every workload, also to a user who may not list it, a cut-off list loses its note when many
// objects match, and an object that names another workload, or a Secret of a volume that no
// container mounts, is linked.
#[tokio::test]
async fn a_workload_links_back_only_to_objects_that_name_it_or_a_secret_it_mounts() {
    let mut other = scaled_object();
    other["metadata"]["name"] = json!("other");
    other["spec"]["scaleTargetRef"] = json!({"name": "web", "kind": "StatefulSet"});
    let mut retired = scaled_object();
    retired["metadata"]["name"] = json!("retired");
    retired["spec"]["scaleTargetRef"]["apiVersion"] = json!("apps/v1beta1");
    let mut unrelated = certificate(json!({"secretName": "api-tls"}));
    unrelated["metadata"]["name"] = json!("api-cert");
    let cluster = |scaled: Option<Value>, certs: Option<Value>| {
        let mut cluster =
            BTreeMap::from([(DEPLOYMENT.to_string(), deployment("2026-01-01T00:00:00Z"))]);
        cluster.extend(scaled.map(|body| (SCALED.to_string(), body)));
        cluster.extend(certs.map(|body| (CERTS.to_string(), body)));
        read(cluster, "apps/v1", "Deployment", "web", Some("web-uid"))
    };

    let related = cluster(
        Some(list(vec![scaled_object(), other, retired], "")),
        Some(list(vec![certificate(json!({})), unrelated], "")),
    );
    let related = related.await.unwrap();
    let links: Vec<_> = related
        .links
        .iter()
        .map(|link| {
            (
                link.label.as_str(),
                link.object.as_ref().unwrap().name.as_str(),
            )
        })
        .collect();
    assert_eq!(links, [("Scaled by", "web"), ("Certificate", "web-cert")]);
    assert_eq!(related.notes, Vec::<String>::new());

    let denied = || Some(status(403, "Forbidden", ""));
    assert_eq!(cluster(denied(), denied()).await, None);
    assert_eq!(cluster(None, None).await, None);

    let many = (0..=project::MAX_ITEMS).map(|_| certificate(json!({})));
    let gaps = Cluster::from([
        (DEPLOYMENT.into(), deployment("2026-01-01T00:00:00Z")),
        (SCALED.into(), denied().unwrap()),
        (
            "/apis/keda.sh/v1alpha1".into(),
            json!({
                "kind": "APIResourceList", "groupVersion": "keda.sh/v1alpha1",
                "resources": [{
                    "name": "scaledobjects", "singularName": "scaledobject", "namespaced": true,
                    "kind": "ScaledObject", "verbs": ["list"],
                }],
            }),
        ),
        (CERTS.into(), list(many.collect(), "more")),
    ]);
    let gaps = read(gaps, "apps/v1", "Deployment", "web", Some("web-uid"));
    let gaps = gaps.await.unwrap();
    assert!(gaps.notes[0].contains("no permission to list scaledobjects"));
    assert!(gaps.notes[1].contains("only the first 500 certificates"));
    assert_eq!(gaps.notes[2], "1 more certificates lead here.");
    assert!(
        read(Cluster::new(), "v1", "Service", "web", None)
            .await
            .is_none()
    );
}
