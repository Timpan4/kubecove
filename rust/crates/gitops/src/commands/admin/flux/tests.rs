//! Failure modes covered: a name shown to a user without access, an administrative read before the
//! gate, an unread flag shown as allowed, an unread kind shown as a known identity, a gap read as absence,
//! a late object missed, and a credential in the result.
use super::*;
use crate::models::{
    FluxExportPurpose, FluxTenantBoundary, FluxTenantIdentity, GitOpsProviderState,
    GitOpsReadOutcome,
};
use chrono::{SecondsFormat, TimeDelta};
use http::{Request, Response};
use kube::client::Body;
use kubecove_kube::commands::discovery_fixture::{FixtureKind, client_with_responses};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

mod export;

const REVIEWS: &str = "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews";
const DEPLOYMENTS: &str = "/apis/apps/v1/namespaces/flux-system/deployments";

type Kind = (&'static str, &'static str, &'static str, &'static str);

const FLUX: &[Kind] = &[
    (
        "kustomize.toolkit.fluxcd.io",
        "v1",
        "Kustomization",
        "kustomizations",
    ),
    (
        "helm.toolkit.fluxcd.io",
        "v2",
        "HelmRelease",
        "helmreleases",
    ),
    (
        "source.toolkit.fluxcd.io",
        "v1",
        "GitRepository",
        "gitrepositories",
    ),
];
const FLUX_OPERATOR: &[Kind] = &[
    (
        "fluxcd.controlplane.io",
        "v1",
        "FluxInstance",
        "fluxinstances",
    ),
    (
        "fluxcd.controlplane.io",
        "v1",
        "ResourceSet",
        "resourcesets",
    ),
    (
        "fluxcd.controlplane.io",
        "v1",
        "ResourceSetInputProvider",
        "resourcesetinputproviders",
    ),
];

/// A cluster that answers every access review by resource, and records each path it is asked for.
struct Cluster {
    kinds: Vec<Kind>,
    responses: BTreeMap<String, (u16, Value)>,
    controllers: Vec<Value>,
    allowed: &'static [&'static str],
}

fn list(items: &[Value]) -> (u16, Value) {
    (200, json!({ "metadata": {}, "items": items }))
}

fn denied() -> (u16, Value) {
    (
        403,
        json!({
            "kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
            "message": "forbidden", "reason": "Forbidden", "code": 403,
        }),
    )
}

/// A Deployment as Flux's own manifests write it.
fn controller(component: &str, arguments: &[&str]) -> Value {
    json!({
        "metadata": {
            "name": component, "namespace": "flux-system", "uid": format!("uid-{component}"),
            "labels": {
                "app.kubernetes.io/part-of": "flux", "app.kubernetes.io/component": component,
                "app.kubernetes.io/version": "v2.7.5",
                "kustomize.toolkit.fluxcd.io/name": "flux-system",
                "kustomize.toolkit.fluxcd.io/namespace": "flux-system",
            },
        },
        "spec": {
            "selector": { "matchLabels": { "app": component } },
            "template": { "spec": {
                "serviceAccountName": component,
                "containers": [{
                    "name": "manager", "image": format!("ghcr.io/fluxcd/{component}:v1.7.0"),
                    "args": arguments,
                    "env": [{ "name": "TOKEN", "value": "s3cret" }],
                }],
            } },
        },
    })
}

impl Cluster {
    fn new(kinds: &[Kind]) -> Self {
        let mut cluster = Self {
            kinds: kinds.to_vec(),
            responses: BTreeMap::new(),
            controllers: Vec::new(),
            allowed: &["deployments", "kustomizations"],
        };
        for kind in kinds {
            cluster
                .responses
                .insert(cluster.path(kind.2, None), list(&[]));
        }
        cluster
    }

    /// kustomize-controller and helm-controller with the same arguments.
    fn locked(mut self, arguments: &[&str]) -> Self {
        self.controllers = vec![
            controller("kustomize-controller", arguments),
            controller("helm-controller", arguments),
        ];
        self
    }

    fn path(&self, kind: &str, namespace: Option<&str>) -> String {
        let (group, version, _, plural) = self.kinds.iter().find(|known| known.2 == kind).unwrap();
        let namespace = namespace.map_or_else(String::new, |name| format!("namespaces/{name}/"));
        format!("/apis/{group}/{version}/{namespace}{plural}")
    }

    /// Stores an object in the lists of its namespace and, unless denied, of the cluster.
    fn with(mut self, kind: &str, id: &str, spec: Value, status: Value) -> Self {
        let (namespace, name) = id.split_once('/').unwrap();
        let object = json!({
            "metadata": { "name": name, "namespace": namespace, "uid": format!("uid-{name}"), "generation": 1 },
            "spec": spec, "status": status,
        });
        for path in [self.path(kind, None), self.path(kind, Some(namespace))] {
            let (_, body) = self.responses.entry(path).or_insert_with(|| list(&[]));
            if let Some(items) = body["items"].as_array_mut() {
                items.push(object.clone());
            }
        }
        self
    }

    fn answer(mut self, path: &str, answer: (u16, Value)) -> Self {
        self.responses.insert(path.to_owned(), answer);
        self
    }

    fn account(self, namespace: &str, name: &str) -> Self {
        self.answer(
            &format!("/api/v1/namespaces/{namespace}/serviceaccounts/{name}"),
            (
                200,
                json!({
                    "kind": "PartialObjectMetadata", "apiVersion": "meta.k8s.io/v1",
                    "metadata": { "name": name, "namespace": namespace },
                }),
            ),
        )
    }

    fn serve(mut self) -> (Client, Arc<Mutex<Vec<String>>>) {
        for path in [DEPLOYMENTS, "/apis/apps/v1/deployments"] {
            self.responses
                .entry(path.to_owned())
                .or_insert_with(|| list(&self.controllers));
        }
        self.responses
            .entry("/apis/apps/v1/statefulsets".to_owned())
            .or_insert_with(|| list(&[]));
        let kinds: Vec<FixtureKind> = self
            .kinds
            .iter()
            .map(|&(group, version, kind, plural)| FixtureKind {
                group,
                version,
                kind,
                plural,
                namespaced: true,
            })
            .collect();
        let objects = client_with_responses(&kinds, self.responses);
        let allowed = self.allowed;
        let asked = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&asked);
        let (service, mut handle) = tower_test::mock::pair::<Request<Body>, Response<Body>>();
        tokio::spawn(async move {
            while let Some((request, respond)) = handle.next_request().await {
                let path = request.uri().path().to_owned();
                if path == REVIEWS {
                    let body = request.into_body().collect_bytes().await.unwrap();
                    let review: Value = serde_json::from_slice(&body).unwrap();
                    let resource = &review["spec"]["resourceAttributes"]["resource"];
                    let answer = json!({ "metadata": {}, "spec": {}, "status": {
                        "allowed": allowed.contains(&resource.as_str().unwrap()),
                    } });
                    respond.send_response(
                        Response::builder()
                            .status(201)
                            .body(Body::from(serde_json::to_vec(&answer).unwrap()))
                            .unwrap(),
                    );
                    continue;
                }
                record.lock().unwrap().push(path);
                respond.send_response(objects.send(request).await.unwrap());
            }
        });
        (Client::new(service, "default"), asked)
    }

    async fn inventory(self, namespaces: &[&str]) -> FluxAdminInventory {
        let (client, _) = self.serve();
        let namespaces: Vec<String> = namespaces.iter().map(|name| (*name).to_owned()).collect();
        let health = crate::commands::admin::health(&client, "dev", &[], GitOpsProvider::Flux)
            .await
            .unwrap();
        let found = inventory(&client, "dev", &namespaces, health)
            .await
            .unwrap();
        let text = serde_json::to_string(&found).unwrap();
        assert!(!text.contains("s3cret"), "{text}");
        found
    }
}

fn source(namespace: &str) -> Value {
    json!({ "kind": "GitRepository", "name": "platform", "namespace": namespace })
}

fn tenant<'a>(found: &'a FluxAdminInventory, namespace: &str) -> &'a FluxTenantBoundary {
    found
        .tenants
        .iter()
        .find(|tenant| tenant.namespace == namespace)
        .unwrap()
}

fn ago(minutes: i64) -> String {
    (Utc::now() - TimeDelta::minutes(minutes)).to_rfc3339_opts(SecondsFormat::Secs, true)
}

// A tenant may list Deployments in their namespace, and Applications or Kustomizations of their own.
#[tokio::test]
async fn without_access_nothing_is_read_or_named() {
    for allowed in [&["deployments"][..], &["kustomizations"], &[]] {
        let mut cluster = Cluster::new(FLUX).locked(&[]).with(
            "Kustomization",
            "team-secret/apps",
            json!({ "sourceRef": source("flux-system") }),
            json!({}),
        );
        cluster.allowed = allowed;
        let (client, asked) = cluster.serve();
        let health = crate::commands::admin::health(&client, "dev", &[], GitOpsProvider::Flux)
            .await
            .unwrap();
        asked.lock().unwrap().clear();
        let found = inventory(&client, "dev", &["team-a".to_owned()], health)
            .await
            .unwrap();

        assert!(!found.access.allowed);
        let reason = found.access.reason.clone().unwrap();
        assert!(reason.starts_with("Administration needs list "), "{reason}");
        assert_eq!(
            found.access.required_permission,
            "list deployments.apps in flux-system and list kustomizations.kustomize.toolkit.fluxcd.io in all namespaces"
        );
        assert_eq!(*asked.lock().unwrap(), Vec::<String>::new());
        let empty = FluxAdminInventory {
            controllers: Vec::new(),
            missing_kinds: Vec::new(),
            unknown_kinds: Vec::new(),
            latency: Vec::new(),
            source_failures: Vec::new(),
            tenants: Vec::new(),
            cross_namespace: Vec::new(),
            impersonation: Vec::new(),
            operator: None,
            read_gaps: Vec::new(),
            ..found.clone()
        };
        assert_eq!(found, empty);
    }
}

#[tokio::test]
async fn the_flags_decide_what_a_reference_and_an_account_mean() {
    let cluster = || {
        Cluster::new(FLUX).with(
            "Kustomization",
            "team-a/apps",
            json!({
                "sourceRef": source("flux-system"),
                "dependsOn": [{ "name": "infra", "namespace": "flux-system" }, { "name": "near" }],
            }),
            json!({}),
        )
    };
    let open = cluster().locked(&["--log-level=info"]).inventory(&[]).await;
    assert_eq!(open.controllers.len(), 2);
    assert_eq!(
        open.controllers[0].cross_namespace_refs_blocked,
        Some(false)
    );
    assert_eq!(open.controllers[0].default_service_account, None);
    assert_eq!(open.cross_namespace.len(), 2, "{:?}", open.cross_namespace);
    assert_eq!(open.cross_namespace[0].blocked, Some(false));
    assert_eq!(
        tenant(&open, "team-a").identity,
        FluxTenantIdentity::Controller
    );
    assert_eq!(
        open.impersonation,
        [] as [kubecove_models::FluxImpersonation; 0]
    );

    let locked = cluster()
        .locked(&[
            "--no-cross-namespace-refs=true",
            "--default-service-account=tenant",
        ])
        .account("team-a", "tenant")
        .inventory(&[])
        .await;
    assert_eq!(
        locked.controllers[0].cross_namespace_refs_blocked,
        Some(true)
    );
    let fields: Vec<_> = locked
        .cross_namespace
        .iter()
        .map(|reference| (reference.field.as_str(), reference.blocked))
        .collect();
    // The controllers do not check a dependency against the flag.
    assert_eq!(
        fields,
        [
            ("spec.sourceRef", Some(true)),
            ("spec.dependsOn", Some(false))
        ]
    );
    assert_eq!(
        tenant(&locked, "team-a").identity,
        FluxTenantIdentity::OwnAccounts
    );
    assert!(locked.impersonation[0].defaulted);
    assert_eq!(locked.impersonation[0].exists, Some(true));

    // Access was reviewed as allowed, and the read itself was refused.
    let unread = cluster()
        .locked(&[])
        .answer(DEPLOYMENTS, denied())
        .inventory(&[])
        .await;
    assert_eq!(unread.controllers[0].cross_namespace_refs_blocked, None);
    assert_eq!(unread.cross_namespace[0].blocked, None);
    let boundary = tenant(&unread, "team-a");
    assert_eq!(boundary.identity, FluxTenantIdentity::NotKnown);
    assert!(
        boundary.detail.starts_with("Not known"),
        "{}",
        boundary.detail
    );
    assert_eq!(
        unread.impersonation,
        [] as [kubecove_models::FluxImpersonation; 0]
    );
    assert!(
        unread
            .read_gaps
            .iter()
            .any(|gap| gap.permission == "list deployments.apps"
                && gap.outcome == GitOpsReadOutcome::Denied)
    );
}

#[tokio::test]
async fn a_denied_list_falls_back_to_namespaces_and_never_shows_the_rest_as_known() {
    let own = json!({ "serviceAccountName": "deployer" });
    let cluster = Cluster::new(FLUX)
        .locked(&[])
        .with("Kustomization", "team-a/apps", own.clone(), json!({}))
        .with("Kustomization", "team-b/apps", own.clone(), json!({}))
        .with("HelmRelease", "team-a/web", own.clone(), json!({}))
        .with("HelmRelease", "team-b/web", own, json!({}));
    let everywhere = cluster.path("HelmRelease", None);
    let found = cluster
        .answer(&everywhere, denied())
        .inventory(&["team-a"])
        .await;

    assert_eq!(
        tenant(&found, "team-a").identity,
        FluxTenantIdentity::OwnAccounts
    );
    assert_eq!(tenant(&found, "team-a").objects, 2);
    let other = tenant(&found, "team-b");
    assert_eq!(other.identity, FluxTenantIdentity::NotKnown);
    assert_eq!(
        other.detail,
        "Not known, because not every HelmRelease here could be read."
    );
    assert!(found.read_gaps.iter().any(|gap| {
        gap.permission == "list helmreleases.helm.toolkit.fluxcd.io" && gap.namespace.is_none()
    }));
}

#[tokio::test]
async fn an_account_counts_only_for_what_is_known_about_it() {
    let applies = |account: &str| json!({ "serviceAccountName": account });
    let mut remote = applies("edge");
    remote["kubeConfig"] = json!({ "secretRef": { "name": "edge-kubeconfig" } });
    let found = Cluster::new(FLUX)
        .locked(&[])
        .with("Kustomization", "team-a/apps", applies("gone"), json!({}))
        .with("Kustomization", "team-b/apps", applies("hidden"), json!({}))
        .with("Kustomization", "team-c/apps", remote, json!({}))
        .with(
            "Kustomization",
            "flux-system/flux-system",
            applies("kustomize-controller"),
            json!({}),
        )
        .account("flux-system", "kustomize-controller")
        .answer("/api/v1/namespaces/team-b/serviceaccounts/hidden", denied())
        .inventory(&[])
        .await;

    let exists: Vec<_> = found
        .impersonation
        .iter()
        .map(|account| (account.service_account.as_str(), account.exists))
        .collect();
    assert_eq!(
        exists,
        [
            ("kustomize-controller", Some(true)),
            ("gone", Some(false)),
            ("hidden", None),
            ("edge", None),
        ]
    );
    // The controller's own account is no boundary, and neither is another cluster.
    assert_eq!(
        tenant(&found, "flux-system").identity,
        FluxTenantIdentity::Controller
    );
    assert_eq!(
        tenant(&found, "team-c").identity,
        FluxTenantIdentity::NotKnown
    );
    assert!(found.read_gaps.iter().any(|gap| {
        gap.permission == "get serviceaccounts" && gap.namespace.as_deref() == Some("team-b")
    }));
}

// Failure mode: a verdict of isolation for an account whose permissions nobody checked, or beside a
// ResourceSet that applies as the operator.
#[tokio::test]
async fn an_unchecked_account_and_a_resource_set_are_named_as_such() {
    let own = json!({ "serviceAccountName": "deployer" });
    let found = Cluster::new(&[FLUX, FLUX_OPERATOR].concat())
        .locked(&[])
        .with("Kustomization", "team-a/apps", own.clone(), json!({}))
        .with("ResourceSet", "team-a/web", own.clone(), json!({}))
        .with("Kustomization", "team-b/apps", own, json!({}))
        .with("ResourceSet", "team-b/web", json!({}), json!({}))
        .with("ResourceSet", "team-c/web", json!({}), json!({}))
        .account("team-a", "deployer")
        .account("team-b", "deployer")
        .inventory(&[])
        .await;

    let named = tenant(&found, "team-a");
    assert_eq!(named.identity, FluxTenantIdentity::OwnAccounts);
    assert_eq!(
        named.detail,
        "2 objects apply as service account deployer in namespace team-a. Its permissions were not checked."
    );
    assert_eq!(found.impersonation[0].objects.len(), 2);
    for namespace in ["team-b", "team-c"] {
        let boundary = tenant(&found, namespace);
        assert_eq!(boundary.identity, FluxTenantIdentity::NotKnown);
        assert!(
            boundary
                .detail
                .contains("1 ResourceSet names no service account"),
            "{}",
            boundary.detail
        );
    }
}

#[tokio::test]
async fn overdue_objects_come_first_and_unreported_ones_are_a_gap() {
    let every = |interval: &str| json!({ "interval": interval });
    let ran = |minutes: i64, took: &str| {
        json!({ "history": [
            { "lastReconciled": ago(minutes + 600), "lastReconciledDuration": "9m0s" },
            { "lastReconciled": ago(minutes), "lastReconciledDuration": took },
        ] })
    };
    let mut suspended = every("5m");
    suspended["suspend"] = json!(true);
    let found = Cluster::new(FLUX)
        .locked(&[])
        .with(
            "Kustomization",
            "team-a/quick",
            every("10m0s"),
            ran(15, "1.5s"),
        )
        .with(
            "Kustomization",
            "team-a/slow",
            every("10m"),
            ran(15, "2m0s"),
        )
        .with("Kustomization", "team-a/late", every("5m"), ran(11, "1s"))
        .with("Kustomization", "team-a/paused", suspended, ran(900, "1s"))
        .with("Kustomization", "team-a/old", every("5m"), json!({}))
        .inventory(&[])
        .await;

    let rows: Vec<_> = found
        .latency
        .iter()
        .map(|row| {
            (
                row.object.name.as_str(),
                row.overdue,
                row.duration.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("late", true, Some("1s")),
            ("slow", false, Some("2m0s")),
            ("quick", false, Some("1.5s")),
        ]
    );
    assert!(
        found
            .read_gaps
            .iter()
            .any(|gap| gap.permission == "read the last reconciliation of 1 Kustomization")
    );
}

#[tokio::test]
async fn a_failing_source_names_its_consumers_and_no_credential() {
    let ready = |status: &str, message: &str| {
        json!({ "observedGeneration": 1, "conditions": [{
            "type": "Ready", "status": status, "reason": "GitOperationFailed", "message": message,
            "lastTransitionTime": "2026-12-01T10:00:00Z", "observedGeneration": 1,
        }] })
    };
    let cluster = Cluster::new(FLUX)
        .locked(&[])
        .with(
            "GitRepository",
            "flux-system/platform",
            json!({ "url": "https://me:s3cret@git.example/platform.git" }),
            ready(
                "False",
                "clone https://me:s3cret@git.example/platform.git: refused",
            ),
        )
        .with(
            "GitRepository",
            "team-a/platform",
            json!({}),
            ready("True", "stored"),
        )
        .with(
            "Kustomization",
            "team-a/shared",
            json!({ "sourceRef": source("flux-system") }),
            json!({}),
        )
        .with(
            "Kustomization",
            "team-a/own",
            json!({ "sourceRef": { "kind": "GitRepository", "name": "platform" } }),
            json!({}),
        );
    let releases = cluster.path("HelmRelease", None);
    let found = cluster.answer(&releases, denied()).inventory(&[]).await;

    let [failure] = found.source_failures.as_slice() else {
        panic!("{:?}", found.source_failures);
    };
    assert_eq!(failure.object.namespace.as_deref(), Some("flux-system"));
    assert!(failure.message.contains("refused"), "{}", failure.message);
    assert_eq!(failure.since.as_deref(), Some("2026-12-01T10:00:00Z"));
    let consumers: Vec<_> = failure
        .dependents
        .objects
        .iter()
        .map(|object| object.name.as_str())
        .collect();
    assert_eq!(consumers, ["shared"]);
    assert!(failure.dependents.hidden.is_some());
}

#[tokio::test]
async fn flux_operator_is_optional() {
    let absent = Cluster::new(FLUX).locked(&[]).inventory(&[]).await;
    assert_ne!(absent.state, GitOpsProviderState::NotInstalled);
    assert_eq!(absent.operator, None);

    let mut cluster = Cluster::new(&[FLUX, FLUX_OPERATOR].concat())
        .locked(&[])
        .with(
            "FluxInstance",
            "flux-system/flux",
            json!({
                "distribution": { "version": "2.8.x" },
                "sync": { "url": "https://me:s3cret@git.example/fleet.git" },
            }),
            json!({ "lastAppliedRevision": "v2.8.0", "components": [{ "name": "source-controller" }] }),
        )
        .with(
            "ResourceSet",
            "flux-system/tenants",
            json!({
                "inputs": [{ "password": "s3cret" }],
                "inputsFrom": [{ "name": "named" }, { "selector": { "matchLabels": { "team": "a" } } }],
            }),
            json!({ "inventory": { "entries": [
                { "id": "team-a_apps_kustomize.toolkit.fluxcd.io_Kustomization", "v": "v1" },
                { "id": "_team-a__Namespace", "v": "v1" },
            ] } }),
        );
    let providers = cluster.path("ResourceSetInputProvider", None);
    let provider = |namespace: &str, name: &str, team: &str| json!({ "metadata": { "name": name, "namespace": namespace, "labels": { "team": team } } });
    cluster = cluster.answer(
        &providers,
        list(&[
            provider("flux-system", "labelled", "a"),
            provider("flux-system", "other", "b"),
            provider("team-a", "elsewhere", "a"),
        ]),
    );
    let operator = cluster.inventory(&[]).await.operator.unwrap();
    assert_eq!(
        operator.instances[0].sync.as_deref(),
        Some("https://git.example/fleet.git")
    );
    assert_eq!(operator.instances[0].components, ["source-controller"]);
    let set = &operator.resource_sets[0];
    let inputs: Vec<_> = set
        .input_providers
        .iter()
        .map(|input| input.name.as_str())
        .collect();
    assert_eq!(inputs, ["named", "labelled"]);
    assert_eq!(set.inline_inputs, 1);
    let generated: Vec<_> = set
        .generated
        .iter()
        .map(|object| (object.api_version.as_deref(), object.namespace.as_deref()))
        .collect();
    assert_eq!(
        generated,
        [
            (Some("kustomize.toolkit.fluxcd.io/v1"), Some("team-a")),
            (Some("v1"), None),
        ]
    );
}
