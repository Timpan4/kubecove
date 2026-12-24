use super::*;
use FluxOperationKind::{Reconcile, Resume, Suspend};

fn available(state: &FluxOperationState) -> Vec<FluxOperationKind> {
    state
        .operations
        .iter()
        .filter(|operation| operation.available)
        .map(|operation| operation.operation)
        .collect()
}

#[tokio::test]
async fn offers_what_the_kind_and_its_suspension_allow() {
    let active = Cluster::with_apps(false, "main@sha1:a", "main@sha1:a");
    let state = active.state(apps()).await.expect("state");
    assert_eq!(available(&state), [Reconcile, Suspend]);
    assert_eq!(
        state.operations[2].blocked_reason.as_deref(),
        Some("Kustomization flux-system/apps is not suspended.")
    );
    assert_eq!(state.operations.len(), 3);

    let suspended = Cluster::with_release(json!({ "suspend": true }), json!({}));
    let state = suspended.state(release()).await.expect("state");
    assert!(state.suspended);
    assert_eq!(available(&state), [Resume]);
    let listed: Vec<_> = state.operations.iter().map(|one| one.operation).collect();
    assert_eq!(listed, [Reconcile, Suspend, Resume]);
    assert_eq!(
        state.operations[0].blocked_reason.as_deref(),
        Some(
            "HelmRelease flux-system/apps is suspended, so a reconcile request does nothing. Resume it first."
        )
    );
}

#[tokio::test]
async fn asks_for_the_exact_object_and_treats_every_unclear_answer_as_denied() {
    for status in [
        json!({ "allowed": false }),
        json!({ "allowed": true, "denied": true }),
        json!({ "allowed": true, "evaluationError": "private detail" }),
        Value::Null,
    ] {
        let cluster = Cluster::with_apps(false, "main@sha1:a", "main@sha1:a");
        cluster.server(|server| server.permission = status);
        let state = cluster.state(apps()).await.expect("state");
        assert_eq!(available(&state), []);
        let permission = &state.operations[0].permission;
        assert!(!permission.allowed);
        assert!(!permission.reason.contains("private detail"));
        assert_eq!(
            permission.required_permission,
            "patch kustomizations.kustomize.toolkit.fluxcd.io"
        );
        assert_eq!(
            cluster.server(|server| server.permissions.clone()),
            [json!({
                "group": KUSTOMIZE, "version": "v1", "resource": "kustomizations", "verb": "patch",
                "namespace": "flux-system", "name": "apps",
            })]
        );
    }
}

#[tokio::test]
async fn unsupported_kinds_and_versions_get_a_reason_and_no_cluster_request() {
    let cluster = Cluster::new();
    for (kind, api_version, reason) in [
        (
            "ImageUpdateAutomation",
            "image.toolkit.fluxcd.io/v1",
            "commit to Git",
        ),
        (
            "ImageRepository",
            "image.toolkit.fluxcd.io/v1",
            "commit to Git",
        ),
        (
            "Alert",
            "notification.toolkit.fluxcd.io/v1beta3",
            "notification",
        ),
        (
            "HelmRelease",
            "helm.toolkit.fluxcd.io/v2beta2",
            "only at helm.toolkit.fluxcd.io/v2",
        ),
    ] {
        let target = target(kind, api_version);
        let state = cluster.state(target.clone()).await.expect("state");
        assert_eq!(state.operations, []);
        let shown = state.unsupported_reason.expect("reason");
        assert!(shown.contains(reason), "{shown}");
        let error = cluster
            .preview(target, Reconcile)
            .await
            .expect_err("refused");
        assert_eq!(error.kind, AppErrorKind::UnsupportedOperation);
    }
    let foreign = cluster.state(target("Kustomization", "example.com/v1"));
    assert_eq!(
        foreign.await.expect_err("not a Flux kind").kind,
        AppErrorKind::UnsupportedOperation
    );
    assert_eq!(cluster.server(|server| server.requests), 0);
}

#[tokio::test]
async fn an_older_served_version_has_no_operations() {
    let cluster = Cluster::new();
    cluster.server(|server| server.kinds[0].1 = "v1beta2");
    let state = cluster.state(apps()).await.expect("state");
    assert_eq!(state.operations, []);
    assert_eq!(
        state.unsupported_reason.as_deref(),
        Some(
            "KubeCove supports Kustomization operations only at kustomize.toolkit.fluxcd.io/v1, and this cluster serves kustomize.toolkit.fluxcd.io/v1beta2."
        )
    );
    assert!(cluster.preview(apps(), Reconcile).await.is_err());
    assert!(cluster.server(|server| server.dry_runs.is_empty()));
}

#[tokio::test]
async fn a_deleting_object_and_an_oci_helm_repository_have_nothing_available() {
    let cluster = Cluster::with_apps(false, "main@sha1:a", "main@sha1:a");
    cluster.server(|server| {
        server.object("Kustomization", "flux-system/apps")["metadata"]["deletionTimestamp"] =
            json!("2026-12-23T10:00:00Z");
    });
    let state = cluster.state(apps()).await.expect("state");
    assert_eq!(available(&state), []);

    cluster.add(
        "HelmRepository",
        "flux-system/apps",
        json!({ "type": "oci", "url": "oci://registry.example.com/charts" }),
        json!({}),
    );
    let state = cluster
        .state(target("HelmRepository", "source.toolkit.fluxcd.io/v1"))
        .await
        .expect("state");
    assert_eq!(available(&state), []);
}
