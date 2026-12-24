use super::get_gitops_controller_health;
use crate::commands::{BackendCancellationRegistry, FixedClusterAccess};
use crate::models::{
    AppErrorKind, GitOpsControllerHealth, GitOpsControllerState, GitOpsProviderHealth,
    GitOpsProviderState, GitOpsReadOutcome, GitOpsTransitionSource, GitOpsVersionSource,
};
use crate::runtime::State;
use kubecove_kube::commands::discovery_fixture::{self, FixtureKind};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const DEPLOYMENTS: &str = "/apis/apps/v1/deployments";
const STATEFUL_SETS: &str = "/apis/apps/v1/statefulsets";
const REVIEWS: &str = "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews";

const APPLICATION: FixtureKind = FixtureKind {
    group: "argoproj.io",
    version: "v1alpha1",
    kind: "Application",
    plural: "applications",
    namespaced: true,
};
const KUSTOMIZATION_V1: FixtureKind = FixtureKind {
    group: "kustomize.toolkit.fluxcd.io",
    version: "v1",
    kind: "Kustomization",
    plural: "kustomizations",
    namespaced: true,
};
const KUSTOMIZATION_BETA: FixtureKind = FixtureKind {
    version: "v1beta2",
    ..KUSTOMIZATION_V1
};

fn list(items: Vec<Value>) -> (u16, Value) {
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

fn review(allowed: bool) -> (u16, Value) {
    (
        201,
        json!({ "metadata": {}, "spec": {}, "status": { "allowed": allowed } }),
    )
}

/// A ready workload with one container and the standard labels.
fn workload(part_of: &str, component: &str, namespace: &str, image: &str) -> Value {
    json!({
        "metadata": {
            "name": format!("{part_of}-{component}"), "namespace": namespace, "generation": 3,
            "uid": format!("uid-{component}"),
            "labels": {
                "app.kubernetes.io/part-of": part_of,
                "app.kubernetes.io/component": component,
            },
        },
        "spec": {
            "replicas": 1,
            "selector": { "matchLabels": { "app": component } },
            "template": { "spec": { "containers": [{
                "name": "main", "image": image,
                "env": [{ "name": "TOKEN", "value": "env-secret" }], "args": ["--secret=arg-secret"],
            }] } },
        },
        "status": {
            "observedGeneration": 3, "replicas": 1, "updatedReplicas": 1, "readyReplicas": 1,
            "conditions": [{
                "type": "Available", "status": "True", "lastTransitionTime": "2026-12-01T10:00:00Z",
            }],
        },
    })
}

fn owned_by(uid: &str) -> Value {
    json!([{ "apiVersion": "apps/v1", "kind": "Owner", "name": "owner", "uid": uid, "controller": true }])
}

/// The `ReplicaSet` of the Deployment that runs `component`.
fn replica_set(component: &str) -> Value {
    json!({ "metadata": {
        "name": format!("{component}-1"), "namespace": "argocd", "uid": format!("set-{component}"),
        "ownerReferences": owned_by(&format!("uid-{component}")),
    } })
}

fn argo(component: &str, namespace: &str) -> Value {
    workload(
        "argocd",
        component,
        namespace,
        "quay.io:443/argoproj/argocd:v3.4.1",
    )
}

async fn read(
    kinds: &[FixtureKind],
    responses: Vec<(&str, (u16, Value))>,
    namespaces: &[&str],
) -> GitOpsControllerHealth {
    let mut all: BTreeMap<String, (u16, Value)> = [
        (DEPLOYMENTS, list(vec![])),
        (STATEFUL_SETS, list(vec![])),
        (REVIEWS, review(true)),
    ]
    .into_iter()
    .chain(responses)
    .map(|(path, response)| (path.to_owned(), response))
    .collect();
    for namespace in ["argocd", "argocd-two", "flux-system"] {
        all.entry(format!("/api/v1/namespaces/{namespace}/pods"))
            .or_insert_with(|| list(vec![]));
        all.entry(format!("/apis/apps/v1/namespaces/{namespace}/replicasets"))
            .or_insert_with(|| list(vec![replica_set("repo-server")]));
    }
    let cancellations = BackendCancellationRegistry::default();
    FixedClusterAccess::new(discovery_fixture::client_with_responses(kinds, all))
        .scope()
        .run(get_gitops_controller_health(
            "fixture".into(),
            namespaces.iter().map(|name| (*name).to_owned()).collect(),
            None,
            None,
            None,
            State::new(&cancellations),
        ))
        .await
        .expect("controller health")
}

fn providers(health: GitOpsControllerHealth) -> (GitOpsProviderHealth, GitOpsProviderHealth) {
    let [argo, flux] = health.providers.try_into().expect("two providers");
    (argo, flux)
}

// Failure mode: two Argo CD instances merge into one, or one in an unusual
// namespace is missed because the namespace name decides.
#[tokio::test]
async fn instances_are_found_by_labels_and_stay_separate() {
    let mut second = argo("repo-server", "delivery");
    second["metadata"]["labels"]["app.kubernetes.io/instance"] = json!("team-b");
    let mut third = argo("repo-server", "delivery");
    third["metadata"]["name"] = json!("team-a-repo-server");
    third["metadata"]["labels"]["app.kubernetes.io/instance"] = json!("team-a");
    let mut unrelated = argo("repo-server", "argocd");
    unrelated["metadata"]["labels"] = json!({ "app.kubernetes.io/name": "payments" });
    let health = read(
        &[APPLICATION],
        vec![
            (
                DEPLOYMENTS,
                list(vec![second, third, argo("server", "argocd"), unrelated]),
            ),
            ("/api/v1/namespaces/delivery/pods", list(vec![])),
            (
                "/apis/apps/v1/namespaces/delivery/replicasets",
                list(vec![]),
            ),
        ],
        &[],
    )
    .await;

    let (argo, _) = providers(health);
    let found: Vec<_> = argo
        .instances
        .iter()
        .map(|instance| {
            (
                instance.namespace.as_str(),
                instance.instance.as_deref(),
                instance.controllers.len(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            ("argocd", None, 1),
            ("delivery", Some("team-a"), 1),
            ("delivery", Some("team-b"), 1),
        ]
    );
}

// Failure mode: Argo CD Core is reported as broken because it has no server or Dex.
#[tokio::test]
async fn argo_core_is_ready_without_server_or_dex() {
    let health = read(
        &[APPLICATION],
        vec![
            (
                DEPLOYMENTS,
                list(vec![argo("repo-server", "argocd"), argo("redis", "argocd")]),
            ),
            (
                STATEFUL_SETS,
                list(vec![argo("application-controller", "argocd")]),
            ),
        ],
        &[],
    )
    .await;

    let (argo, _) = providers(health);
    assert_eq!(argo.state, GitOpsProviderState::Ready);
    assert!(argo.instances[0].core);
    assert!(
        argo.instances[0]
            .absent
            .iter()
            .all(|absent| !absent.expected)
    );
    let controller = &argo.instances[0].controllers[0];
    assert_eq!(controller.component, "application-controller");
    assert_eq!(controller.kind, "StatefulSet");
}

// Failure mode: a crash-looping container hides behind enough ready replicas,
// or the answer carries environment, arguments or a kubelet message.
#[tokio::test]
async fn a_failing_container_degrades_and_only_its_reason_is_reported() {
    let pod = json!({
        "metadata": { "name": "repo-1", "namespace": "argocd", "ownerReferences": owned_by("set-repo-server") },
        "status": {
            "conditions": [{ "type": "Ready", "status": "False", "lastTransitionTime": "2026-12-02T10:00:00Z" }],
            "containerStatuses": [{
                "name": "argocd-repo-server", "ready": false, "restartCount": 14, "image": "", "imageID": "",
                "state": { "waiting": { "reason": "CrashLoopBackOff", "message": "message-secret" } },
            }],
        },
    });
    let health = read(
        &[APPLICATION],
        vec![
            (DEPLOYMENTS, list(vec![argo("repo-server", "argocd")])),
            ("/api/v1/namespaces/argocd/pods", list(vec![pod])),
        ],
        &[],
    )
    .await;

    let text = serde_json::to_string(&health).expect("serialized health");
    for secret in ["env-secret", "arg-secret", "message-secret"] {
        assert!(!text.contains(secret), "{secret} leaked");
    }
    let (argo, _) = providers(health);
    let controller = &argo.instances[0].controllers[0];
    assert_eq!(argo.state, GitOpsProviderState::Degraded);
    assert_eq!(controller.state, GitOpsControllerState::Degraded);
    assert_eq!(controller.restarts, Some(14));
    assert_eq!(controller.failing[0].reason, "CrashLoopBackOff");
    assert_eq!(controller.version.as_deref(), Some("v3.4.1"));
    assert_eq!(
        controller.last_transition_source,
        Some(GitOpsTransitionSource::DeploymentAvailable)
    );
}

// Failure mode: ready Pods of the previous template vouch for the version of a change that is
// paused, still rolling out, or left to a person or a partition.
#[tokio::test]
async fn a_version_that_is_not_rolled_out_is_not_ready() {
    let state = async |kind: &'static str, spec: Value, status: Value| {
        let mut workload = argo("repo-server", "argocd");
        for (field, value) in spec.as_object().expect("spec") {
            workload["spec"][field] = value.clone();
        }
        let ready = json!({ "observedGeneration": 3, "readyReplicas": 1 });
        workload["status"] = ready;
        for (field, value) in status.as_object().expect("status") {
            workload["status"][field] = value.clone();
        }
        let health = read(&[APPLICATION], vec![(kind, list(vec![workload]))], &[]).await;
        let controller = &providers(health).0.instances[0].controllers[0];
        assert_eq!(controller.version.as_deref(), Some("v3.4.1"));
        controller.state
    };
    let done = || json!({ "replicas": 1, "updatedReplicas": 1 });
    for kind in [DEPLOYMENTS, STATEFUL_SETS] {
        let ready = state(kind, json!({}), done()).await;
        assert_eq!(ready, GitOpsControllerState::Ready, "{kind}");
    }
    let partition = json!({ "updateStrategy": { "rollingUpdate": { "partition": 1 } } });
    for (kind, spec, status) in [
        // Kubernetes leaves a count of zero out.
        (
            DEPLOYMENTS,
            json!({ "paused": true }),
            json!({ "replicas": 1 }),
        ),
        // The new Pod starts beside the old one, which is the one that is ready.
        (
            DEPLOYMENTS,
            json!({}),
            json!({ "replicas": 2, "updatedReplicas": 1 }),
        ),
        (
            STATEFUL_SETS,
            json!({ "updateStrategy": { "type": "OnDelete" } }),
            json!({ "replicas": 1, "currentRevision": "a", "updateRevision": "b" }),
        ),
        (STATEFUL_SETS, partition, json!({ "replicas": 1 })),
    ] {
        let found = state(kind, spec, status.clone()).await;
        assert_eq!(found, GitOpsControllerState::Unknown, "{kind} {status}");
    }
}

// Failure mode: a Pod left by an eviction, a node shutdown or a deletion keeps
// a controller degraded after its replacement is ready.
#[tokio::test]
async fn finished_and_deleted_pods_do_not_degrade_a_ready_controller() {
    let pod = |name: &str, phase: &str, deleted: Option<&str>| {
        json!({
            "metadata": { "name": name, "namespace": "argocd", "deletionTimestamp": deleted, "ownerReferences": owned_by("set-repo-server") },
            "status": { "phase": phase, "containerStatuses": [{
                "name": "argocd-repo-server", "ready": false, "restartCount": 0, "image": "", "imageID": "",
                "state": { "terminated": { "reason": "Error", "exitCode": 137 } },
            }] },
        })
    };
    let state = async |pods: Vec<Value>| {
        let health = read(
            &[APPLICATION],
            vec![
                (DEPLOYMENTS, list(vec![argo("repo-server", "argocd")])),
                ("/api/v1/namespaces/argocd/pods", list(pods)),
            ],
            &[],
        )
        .await;
        providers(health).0.instances[0].controllers[0].state
    };
    let left_over = vec![
        pod("evicted", "Failed", None),
        pod("shutdown", "Succeeded", None),
        pod("deleting", "Running", Some("2026-12-02T10:00:00Z")),
    ];
    assert_eq!(state(left_over).await, GitOpsControllerState::Ready);
    let current = vec![pod("current", "Running", None)];
    assert_eq!(state(current).await, GitOpsControllerState::Degraded);
}

// Failure mode: another workload's Pod with the same labels degrades a ready
// controller and adds its restarts, or unknown ownership reads as no failure.
#[tokio::test]
async fn only_owned_pods_describe_a_controller() {
    let pod = |name: &str, owner: Value, reason: &str| {
        json!({
            "metadata": { "name": name, "namespace": "argocd", "ownerReferences": owner },
            "status": { "phase": "Running", "containerStatuses": [{
                "name": "main", "ready": false, "restartCount": 9, "image": "", "imageID": "",
                "state": { "waiting": { "reason": reason } },
            }] },
        })
    };
    let pods = || {
        list(vec![
            pod("job-1", owned_by("uid-job"), "CrashLoopBackOff"),
            pod("bare", json!([]), "CrashLoopBackOff"),
            pod(
                "controller-0",
                owned_by("uid-application-controller"),
                "ContainerCreating",
            ),
        ])
    };
    let responses = |extra: Option<(&'static str, (u16, Value))>| {
        [
            (DEPLOYMENTS, list(vec![argo("repo-server", "argocd")])),
            (
                STATEFUL_SETS,
                list(vec![argo("application-controller", "argocd")]),
            ),
            ("/api/v1/namespaces/argocd/pods", pods()),
        ]
        .into_iter()
        .chain(extra)
        .collect::<Vec<_>>()
    };
    let (argo_health, _) = providers(read(&[APPLICATION], responses(None), &[]).await);
    let rows = &argo_health.instances[0].controllers;
    assert_eq!(argo_health.state, GitOpsProviderState::Ready);
    assert_eq!((rows[0].restarts, rows[1].restarts), (Some(9), Some(0)));

    let sets = ("/apis/apps/v1/namespaces/argocd/replicasets", denied());
    let (argo_health, _) = providers(read(&[APPLICATION], responses(Some(sets)), &[]).await);
    let rows = &argo_health.instances[0].controllers;
    assert_eq!((rows[0].restarts, rows[1].restarts), (Some(9), None));
    assert_eq!(argo_health.read_gaps.len(), 1);
    assert_eq!(argo_health.read_gaps[0].permission, "list replicasets.apps");
}

// Failure mode: a saved namespace past a limit is skipped without a word.
#[tokio::test]
async fn every_requested_namespace_is_searched() {
    let names: Vec<String> = (0..25).map(|index| format!("team-{index}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let health = read(
        &[APPLICATION],
        vec![
            (DEPLOYMENTS, denied()),
            (STATEFUL_SETS, denied()),
            (
                "/apis/apps/v1/namespaces/team-24/deployments",
                list(vec![argo("repo-server", "team-24")]),
            ),
        ],
        &names,
    )
    .await;
    let (argo, _) = providers(health);
    assert_eq!(argo.instances[0].namespace, "team-24");
}

// Failure mode: a version that did not answer looks like one the cluster removed.
#[tokio::test]
async fn an_unanswered_version_is_named_beside_a_served_one() {
    let health = read(
        &[KUSTOMIZATION_V1, KUSTOMIZATION_BETA],
        vec![(
            "/apis/kustomize.toolkit.fluxcd.io/v1beta2",
            (
                503,
                json!({ "kind": "Status", "status": "Failure", "code": 503 }),
            ),
        )],
        &[],
    )
    .await;
    let (argo, flux) = providers(health);
    assert_eq!(flux.served_apis[0].versions, ["v1"]);
    assert_eq!(flux.unknown_kinds, ["kustomize.toolkit.fluxcd.io/v1beta2"]);
    assert_eq!(argo.unknown_kinds, Vec::<String>::new());
}

// Failure mode: a registry port or a digest is read as a version, or a label
// is presented as the version of an image pinned by digest.
#[tokio::test]
async fn versions_name_their_source_and_a_digest_has_none() {
    let labelled = |component: &str, image: &str| {
        let mut row = workload("flux", component, "flux-system", image);
        row["metadata"]["labels"]["app.kubernetes.io/version"] = json!("v2.9.0");
        row
    };
    let health = read(
        &[],
        vec![(
            DEPLOYMENTS,
            list(vec![
                labelled("source-controller", "registry:5000/source@sha256:abc"),
                labelled("kustomize-controller", "registry:5000/kustomize"),
                labelled("helm-controller", "registry:5000/helm:v1.4.0@sha256:abc"),
            ]),
        )],
        &[],
    )
    .await;

    let (_, flux) = providers(health);
    let versions: Vec<_> = flux.instances[0]
        .controllers
        .iter()
        .map(|row| (row.version.as_deref(), row.version_source))
        .collect();
    assert_eq!(
        versions,
        [
            (None, GitOpsVersionSource::DigestOnly),
            (Some("v2.9.0"), GitOpsVersionSource::VersionLabel),
            (Some("v1.4.0"), GitOpsVersionSource::ImageTag),
        ]
    );
}

// Failure mode: a sidecar whose name is an alias lends the controller its version.
#[tokio::test]
async fn the_component_name_wins_over_an_alias() {
    let mut row = argo("repo-server", "argocd");
    row["spec"]["template"]["spec"]["containers"] = json!([
        { "name": "manager", "image": "sidecar:v9" },
        { "name": "argocd-repo-server", "image": "argocd:v3.4.1" },
    ]);
    let health = read(&[APPLICATION], vec![(DEPLOYMENTS, list(vec![row]))], &[]).await;
    let (argo, _) = providers(health);
    let version = argo.instances[0].controllers[0].version.as_deref();
    assert_eq!(version, Some("v3.4.1"));
}

// Failure mode: absent image controllers count as a failure, a missing
// controller whose CRDs are served does not, or only one served version shows.
#[tokio::test]
async fn flux_expects_only_controllers_whose_crds_are_served() {
    let health = read(
        &[KUSTOMIZATION_V1, KUSTOMIZATION_BETA],
        vec![(
            DEPLOYMENTS,
            list(vec![workload(
                "flux",
                "source-controller",
                "flux-system",
                "source:v1",
            )]),
        )],
        &[],
    )
    .await;

    let (_, flux) = providers(health);
    let expected: Vec<&str> = flux.instances[0]
        .absent
        .iter()
        .filter(|absent| absent.expected)
        .map(|absent| absent.component.as_str())
        .collect();
    assert_eq!(expected, ["kustomize-controller"]);
    assert_eq!(flux.instances[0].absent.len(), 5);
    assert_eq!(flux.state, GitOpsProviderState::Incomplete);
    assert_eq!(flux.served_apis[0].versions, ["v1", "v1beta2"]);
    assert!(flux.missing_kinds.contains(&"ImagePolicy".to_owned()));
}

// Failure mode: a denied list reads as "not installed", or served CRDs without
// controllers do.
#[tokio::test]
async fn not_found_is_not_reported_as_not_installed() {
    let health = read(&[APPLICATION], vec![(REVIEWS, review(false))], &[]).await;
    let (argo, flux) = providers(health);
    assert_eq!(argo.state, GitOpsProviderState::NotFound);
    assert_eq!(flux.state, GitOpsProviderState::NotInstalled);
    assert_eq!(argo.read_gaps.len(), 1);
    assert_eq!(
        argo.read_gaps[0].permission,
        "list, watch, get applications.argoproj.io"
    );
    assert_eq!(argo.read_gaps[0].outcome, GitOpsReadOutcome::Denied);

    let health = read(
        &[],
        vec![(DEPLOYMENTS, denied()), (STATEFUL_SETS, denied())],
        &[],
    )
    .await;
    let (argo, flux) = providers(health);
    assert_eq!(argo.state, GitOpsProviderState::Unreadable);
    assert_eq!(flux.state, GitOpsProviderState::Unreadable);
}

// Failure mode: a namespace-scoped user sees nothing, or a controller hidden
// by a denied StatefulSet list is reported as absent.
#[tokio::test]
async fn a_denied_cluster_list_falls_back_to_namespaces_and_keeps_the_gap() {
    let health = read(
        &[APPLICATION],
        vec![
            (DEPLOYMENTS, denied()),
            (STATEFUL_SETS, denied()),
            (
                "/apis/apps/v1/namespaces/argocd-two/deployments",
                list(vec![argo("repo-server", "argocd-two")]),
            ),
            ("/apis/apps/v1/namespaces/argocd-two/statefulsets", denied()),
            ("/apis/apps/v1/namespaces/argocd/deployments", denied()),
            ("/apis/apps/v1/namespaces/argocd/statefulsets", denied()),
            ("/apis/apps/v1/namespaces/flux-system/deployments", denied()),
            (
                "/apis/apps/v1/namespaces/flux-system/statefulsets",
                denied(),
            ),
            ("/api/v1/namespaces/argocd-two/pods", denied()),
        ],
        &["argocd-two"],
    )
    .await;

    let (argo, _) = providers(health);
    let instance = &argo.instances[0];
    assert_eq!(argo.state, GitOpsProviderState::Incomplete);
    assert!(!instance.complete);
    assert_eq!(instance.absent, []);
    assert_eq!(instance.controllers[0].restarts, None);
    let gaps: Vec<_> = argo
        .read_gaps
        .iter()
        .map(|gap| (gap.permission.as_str(), gap.namespace.as_deref()))
        .collect();
    assert_eq!(
        gaps,
        [
            ("list deployments.apps", None),
            ("list deployments.apps", Some("argocd")),
            ("list statefulsets.apps", None),
            ("list statefulsets.apps", Some("argocd")),
            ("list statefulsets.apps", Some("argocd-two")),
            ("list pods", Some("argocd-two")),
        ]
    );
}

// Failure mode: a denied read of the other provider's usual namespace is dropped though the
// user asked for it, or though this provider runs there.
#[tokio::test]
async fn a_shared_namespace_keeps_its_denied_read() {
    let sets = "/apis/apps/v1/namespaces/flux-system/statefulsets";
    let gaps = async |rows: Vec<Value>, requested: &[&str]| {
        let responses = vec![
            (DEPLOYMENTS, denied()),
            (STATEFUL_SETS, denied()),
            ("/apis/apps/v1/namespaces/argocd/deployments", list(vec![])),
            ("/apis/apps/v1/namespaces/argocd/statefulsets", list(vec![])),
            (
                "/apis/apps/v1/namespaces/flux-system/deployments",
                list(rows),
            ),
            (sets, denied()),
        ];
        let (argo, _) = providers(read(&[APPLICATION], responses, requested).await);
        argo.read_gaps
            .iter()
            .filter(|gap| gap.namespace.as_deref() == Some("flux-system"))
            .count()
    };
    assert_eq!(gaps(vec![], &[]).await, 0);
    assert_eq!(gaps(vec![], &["flux-system"]).await, 1);
    let here = vec![argo("repo-server", "flux-system")];
    assert_eq!(gaps(here, &[]).await, 1);
}

// Failure mode: "every controller is ready" beside an optional one that is stopped.
#[tokio::test]
async fn a_stopped_optional_controller_is_not_called_ready() {
    let mut dex = argo("dex-server", "argocd");
    dex["spec"]["replicas"] = json!(0);
    dex["status"]["readyReplicas"] = json!(0);
    let health = read(
        &[APPLICATION],
        vec![
            (DEPLOYMENTS, list(vec![argo("repo-server", "argocd"), dex])),
            (
                STATEFUL_SETS,
                list(vec![argo("application-controller", "argocd")]),
            ),
        ],
        &[],
    )
    .await;
    let (argo, _) = providers(health);
    assert_eq!(argo.state, GitOpsProviderState::Ready);
    assert_eq!(argo.detail, "All required controllers are ready.");
}

// Failure mode: a rollout whose status is stale reads as ready, or a stopped
// required controller does.
#[tokio::test]
async fn stale_status_and_scaled_to_zero_are_not_ready() {
    let mut stale = argo("repo-server", "argocd");
    stale["metadata"]["generation"] = json!(4);
    let mut stopped = argo("application-controller", "argocd");
    stopped["spec"]["replicas"] = json!(0);
    stopped["status"]["readyReplicas"] = json!(0);
    let health = read(
        &[APPLICATION],
        vec![
            (DEPLOYMENTS, list(vec![stale])),
            (STATEFUL_SETS, list(vec![stopped])),
        ],
        &[],
    )
    .await;

    let (argo, _) = providers(health);
    let states: Vec<_> = argo.instances[0]
        .controllers
        .iter()
        .map(|row| row.state)
        .collect();
    assert_eq!(
        states,
        [
            GitOpsControllerState::ScaledToZero,
            GitOpsControllerState::Unknown
        ]
    );
    assert_eq!(argo.state, GitOpsProviderState::Incomplete);
}

// Failure mode: an old replica that is still ready hides a rollout that gave up.
#[tokio::test]
async fn a_failed_rollout_is_degraded_beside_a_ready_old_replica() {
    let mut stuck = argo("repo-server", "argocd");
    stuck["status"]["conditions"] =
        json!([{ "type": "Progressing", "status": "False", "reason": "ProgressDeadlineExceeded" }]);
    let state = async |row: Value| {
        let health = read(&[APPLICATION], vec![(DEPLOYMENTS, list(vec![row]))], &[]).await;
        providers(health).0.instances[0].controllers[0].state
    };
    assert_eq!(state(stuck.clone()).await, GitOpsControllerState::Degraded);
    // The condition describes the previous rollout until the new spec is observed.
    stuck["metadata"]["generation"] = json!(4);
    assert_eq!(state(stuck).await, GitOpsControllerState::Unknown);
}

// Failure mode: leaving the page does not stop the reads.
#[tokio::test]
async fn cancelling_the_scope_stops_the_read() {
    // The API server never answers.
    let (service, _handle) = tower_test::mock::pair::<
        http::Request<kube::client::Body>,
        http::Response<kube::client::Body>,
    >();
    let cancellations = BackendCancellationRegistry::default();
    let access = FixedClusterAccess::new(kube::Client::new(service, "default")).scope();
    let pending = access.run(get_gitops_controller_health(
        "fixture".into(),
        Vec::new(),
        None,
        Some("request".into()),
        Some("scope".into()),
        State::new(&cancellations),
    ));
    let cancel = async {
        tokio::task::yield_now().await;
        assert_eq!(cancellations.cancel_scope("scope"), 1);
    };
    let (result, ()) = tokio::join!(pending, cancel);
    assert_eq!(result.unwrap_err().kind, AppErrorKind::Cancelled);
}

/// The native client spawns the command, so its future must be `Send + 'static`.
#[test]
fn the_command_future_can_be_spawned() {
    fn spawnable<T: Send + 'static>(_: T) {}
    spawnable(async {
        let cancellations = BackendCancellationRegistry::default();
        get_gitops_controller_health(
            "kind".to_owned(),
            Vec::new(),
            None,
            None,
            None,
            State::new(&cancellations),
        )
        .await
    });
}
