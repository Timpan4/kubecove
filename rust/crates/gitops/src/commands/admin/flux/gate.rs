//! Who may see the administration of Flux.
use super::super::access::{self, Required};
use crate::models::{GitOpsAdminAccess, GitOpsProviderHealth};
use kube::Client;

/// Where Flux's own manifests install it.
pub(super) const USUAL_NAMESPACE: &str = "flux-system";

/// Every namespace with a Flux controller. A Deployment list that was denied can hide the real
/// installation behind another one, so the usual namespace then counts too.
pub(super) fn controller_namespaces(health: &GitOpsProviderHealth) -> Vec<String> {
    let mut namespaces: Vec<String> = health
        .instances
        .iter()
        .map(|instance| instance.namespace.clone())
        .collect();
    let unread = health
        .read_gaps
        .iter()
        .any(|gap| gap.permission == "list deployments.apps");
    if unread || namespaces.is_empty() {
        namespaces.push(USUAL_NAMESPACE.to_owned());
    }
    namespaces.sort_unstable();
    namespaces.dedup();
    namespaces
}

/// The controllers' Deployments and the Kustomizations of every tenant. A tenant may have either
/// permission in their own namespace, and has neither of these.
pub(super) async fn check(client: &Client, namespaces: &[String]) -> GitOpsAdminAccess {
    let mut permissions = Vec::new();
    let mut reason = None;
    for namespace in namespaces {
        let access = access::check(
            client,
            &Required {
                verb: "list",
                group: "apps",
                resource: "deployments",
                namespace,
            },
        )
        .await;
        permissions.push(access.required_permission);
        reason = reason.or(access.reason);
    }
    let everywhere = access::check(
        client,
        &Required {
            verb: "list",
            group: "kustomize.toolkit.fluxcd.io",
            resource: "kustomizations",
            namespace: "",
        },
    )
    .await;
    // The shared text ends with the namespace, which is empty for all of them.
    let permission = format!("{}all namespaces", everywhere.required_permission);
    reason = reason.or(everywhere
        .reason
        .map(|reason| reason.replacen(&everywhere.required_permission, &permission, 1)));
    permissions.push(permission);
    GitOpsAdminAccess {
        allowed: reason.is_none(),
        required_permission: permissions.join(" and "),
        reason,
    }
}
