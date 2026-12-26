//! Read-only reverse trace: from one source to everything that takes content from it.
//!
//! `listing` reads each permitted context, `node` reduces an object to its links, `repository`
//! compares addresses and `chain` follows the links from the source.
mod chain;
mod listing;
mod node;
pub(in crate::commands) mod repository;

#[cfg(test)]
mod tests;

use super::argo::report::object_ref;
use super::flux::object::Reader;
use super::{identity, read_gap, replaced_gap};
use crate::commands::gitops_crd::{find_api_resource, get_crd_object};
use crate::commands::{BackendCancellationRegistry, ClusterAccess, FiniteRead, diagnostic_field};
use crate::models::{
    AppError, AppErrorKind, DeliveryGap, DeliveryGapReason, DeliveryIdentity, DeliveryObjectRef,
    SourceConsumers, SourceConsumersScope, SourceConsumersTarget, SourceContextCoverage,
    SourceCoverageState,
};
use crate::runtime::State;
use chrono::{SecondsFormat, Utc};
use kube::api::DynamicObject;
use kubecove_kube::commands::helpers::{validate_namespace, validate_path_segment};
use kubecove_kube::commands::list_projection::bounded_join_all;
use kubecove_kube::commands::{ClusterLiveStore, ListClient};
use listing::{Kind, Listed};
use node::Node;
use repository::RepositoryKind;
use std::future::Future;

const CONCURRENT_CONTEXTS: usize = 4;
/// Contexts read besides the source's own. The rest are reported as unread.
const MAX_CONTEXTS: usize = 16;

const ARGO: &str = "argoproj.io";
const SOURCES: &str = "source.toolkit.fluxcd.io";

pub async fn get_source_consumers(
    cluster_context: String,
    target: SourceConsumersTarget,
    scope: SourceConsumersScope,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    live_store: State<'_, ClusterLiveStore>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<SourceConsumers, AppError> {
    validate(&cluster_context, &target, &scope)?;
    FiniteRead::new("get_source_consumers")
        .label("context", &cluster_context)
        .label("kind", &target.kind)
        .label("namespace", &target.namespace)
        .label("name", &target.name)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            Box::pin(async move {
                let access = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .sharing_lists(&live_store);
                let connect = |cluster: String| {
                    let access = access.clone();
                    async move { access.list_client(&cluster).await }
                };
                find(connect, &cluster_context, &target, &scope).await
            }),
            |found| {
                vec![
                    diagnostic_field("consumers", found.total),
                    diagnostic_field("contexts", found.coverage.len()),
                ]
            },
        )
        .await
}

fn validate(
    cluster: &str,
    target: &SourceConsumersTarget,
    scope: &SourceConsumersScope,
) -> Result<(), AppError> {
    if consumer_kinds(&target.kind).is_none() {
        return Err(AppError::new(
            "unsupported source kind",
            AppErrorKind::UnsupportedOperation,
        ));
    }
    if cluster.trim().is_empty() || scope.contexts.iter().any(|name| name.trim().is_empty()) {
        return Err(AppError::new(
            "a source lookup requires exact contexts",
            AppErrorKind::Validation,
        ));
    }
    validate_path_segment(&target.name, "resource name")?;
    validate_path_segment(&target.namespace, "namespace")?;
    scope
        .namespaces
        .iter()
        .try_for_each(|namespace| validate_namespace(Some(namespace)))
}

fn is_argo(kind: &str) -> bool {
    matches!(kind, "Application" | "ApplicationSet")
}

/// The Flux kinds that can refer to a source of `kind` by name, directly or through others.
/// `None` for a kind that is not a source.
fn consumer_kinds(kind: &str) -> Option<Vec<Kind>> {
    let mut kinds: Vec<Kind> = vec![
        ("kustomize.toolkit.fluxcd.io", "Kustomization"),
        ("helm.toolkit.fluxcd.io", "HelmRelease"),
        ("source.extensions.fluxcd.io", "ArtifactGenerator"),
        (SOURCES, "ExternalArtifact"),
    ];
    match kind {
        "HelmChart" | "ExternalArtifact" | "OCIRepository" => {}
        // One GitRepository can include another by name.
        "GitRepository" => kinds.extend([(SOURCES, "HelmChart"), (SOURCES, "GitRepository")]),
        "HelmRepository" | "Bucket" => kinds.push((SOURCES, "HelmChart")),
        "Application" | "ApplicationSet" => kinds.clear(),
        _ => return None,
    }
    Some(kinds)
}

/// Every kind to list: what can refer to the source by name, and what can name its repositories.
fn kinds(target: &str, repositories: &[RepositoryKind]) -> Vec<Kind> {
    let mut kinds = consumer_kinds(target).unwrap_or_default();
    if is_argo(target) {
        kinds.extend([(ARGO, "Application"), (ARGO, "ApplicationSet")]);
    }
    for repository in repositories {
        let (source, argo): (Kind, _) = match repository {
            RepositoryKind::Git => ((SOURCES, "GitRepository"), true),
            RepositoryKind::Helm | RepositoryKind::HelmOci => ((SOURCES, "HelmRepository"), true),
            RepositoryKind::Oci => ((SOURCES, "OCIRepository"), true),
            RepositoryKind::Bucket => ((SOURCES, "Bucket"), false),
        };
        kinds.push(source);
        kinds.extend(consumer_kinds(source.1).unwrap_or_default());
        if argo {
            kinds.extend([(ARGO, "Application"), (ARGO, "ApplicationSet")]);
        }
    }
    kinds.sort_unstable();
    kinds.dedup();
    kinds
}

async fn find<Connect, Connecting>(
    connect: Connect,
    cluster: &str,
    target: &SourceConsumersTarget,
    scope: &SourceConsumersScope,
) -> Result<SourceConsumers, AppError>
where
    Connect: Fn(String) -> Connecting,
    Connecting: Future<Output = Result<ListClient, AppError>>,
{
    let client = connect(cluster.to_string()).await?;
    let (source, unread) = match read_source(&client, cluster, target).await? {
        Ok(node) => (Some(node), None),
        Err(gap) => (None, Some(gap)),
    };
    let object = source.as_ref().map_or_else(
        || DeliveryObjectRef {
            cluster: cluster.to_string(),
            api_version: None,
            kind: target.kind.clone(),
            namespace: Some(target.namespace.clone()),
            name: target.name.clone(),
            uid: None,
        },
        |node| node.object.clone(),
    );
    let mut found = SourceConsumers {
        read_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        identity: match &unread {
            Some(gap) if gap.reason == DeliveryGapReason::Missing => DeliveryIdentity::Missing,
            Some(_) => DeliveryIdentity::Unreadable,
            None => identity(target.uid.as_deref(), object.uid.as_deref()),
        },
        source: object,
        origins: Vec::new(),
        consumers: Vec::new(),
        total: 0,
        depth_limit: chain::MAX_DEPTH,
        coverage: Vec::new(),
        complete: false,
        summary: String::new(),
        gaps: unread.into_iter().collect(),
    };
    if found.identity == DeliveryIdentity::Replaced {
        found.gaps.push(replaced_gap(&found.source));
        conclude(&mut found, 0);
        return Ok(found);
    }
    if let Some(source) = &source {
        found.origins = source
            .locations
            .iter()
            .map(|location| location.origin.clone())
            .collect();
    }
    let listed = list_contexts(&connect, &client, cluster, target, scope, source.as_ref()).await?;
    let mut clusters = Vec::new();
    for Listed { nodes, coverage } in listed {
        clusters.push(nodes);
        found.coverage.push(coverage);
    }
    let contexts = chain::follow(&mut found, source.as_ref(), &clusters);
    conclude(&mut found, contexts);
    Ok(found)
}

/// What takes content from `source` by an exact reference, among `objects` of its own context. Each
/// object carries its types. An object that only names the same address is left out, because a
/// change of this definition does not reach it. `complete` covers the chains, not the list.
pub(crate) fn declared(source: &DeliveryObjectRef, objects: &[DynamicObject]) -> SourceConsumers {
    let nodes = objects
        .iter()
        .filter_map(|object| {
            let types = object.types.as_ref()?;
            Some(node::read(
                &source.cluster,
                &types.api_version,
                &types.kind,
                object.clone(),
            ))
        })
        .collect();
    let mut found = SourceConsumers {
        read_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        source: source.clone(),
        identity: identity(None, source.uid.as_deref()),
        origins: Vec::new(),
        consumers: Vec::new(),
        total: 0,
        depth_limit: chain::MAX_DEPTH,
        coverage: Vec::new(),
        complete: false,
        summary: String::new(),
        gaps: Vec::new(),
    };
    // Without the source's own node nothing is matched by address.
    chain::follow(&mut found, None, &[nodes]);
    found.complete = found.gaps.is_empty();
    found
}

async fn read_source(
    client: &ListClient,
    cluster: &str,
    target: &SourceConsumersTarget,
) -> Result<Result<Node, DeliveryGap>, AppError> {
    let client = client.client();
    if !is_argo(&target.kind) {
        let reader = Reader::discover(client, cluster, &target.kind).await?;
        let reference = reader.reference(&target.kind, &target.namespace, &target.name);
        return Ok(reader
            .get(&reference)
            .await?
            .map(|object| node::flux(&object)));
    }
    let mut reference = DeliveryObjectRef {
        cluster: cluster.to_string(),
        api_version: None,
        kind: target.kind.clone(),
        namespace: Some(target.namespace.clone()),
        name: target.name.clone(),
        uid: None,
    };
    let Some(resource) = find_api_resource(client, ARGO, &target.kind).await? else {
        return Ok(Err(DeliveryGap {
            reason: DeliveryGapReason::Unavailable,
            message: format!("This cluster does not serve {}.", target.kind),
            object: Some(reference),
        }));
    };
    let namespace = Some(target.namespace.as_str());
    match get_crd_object(client.clone(), &resource, &target.name, namespace).await {
        Ok(object) => {
            reference = object_ref(cluster, &target.kind, &object);
            let version = reference.api_version.unwrap_or(resource.api_version);
            Ok(Ok(node::read(cluster, &version, &target.kind, object)))
        }
        Err(error) => Ok(Err(read_gap(error, reference)?)),
    }
}

/// The source's own context first, then the others in the caller's order.
async fn list_contexts<Connect, Connecting>(
    connect: &Connect,
    client: &ListClient,
    cluster: &str,
    target: &SourceConsumersTarget,
    scope: &SourceConsumersScope,
    source: Option<&Node>,
) -> Result<Vec<Listed>, AppError>
where
    Connect: Fn(String) -> Connecting,
    Connecting: Future<Output = Result<ListClient, AppError>>,
{
    let repositories: Vec<_> = source
        .iter()
        .flat_map(|node| &node.locations)
        .filter_map(|location| Some(location.repository.as_ref()?.kind))
        .collect();
    let kinds = kinds(&target.kind, &repositories);
    let mut namespaces = vec![target.namespace.clone()];
    for namespace in &scope.namespaces {
        if !namespaces.contains(namespace) {
            namespaces.push(namespace.clone());
        }
    }
    let mut others: Vec<&String> = Vec::new();
    for context in &scope.contexts {
        if context != cluster && !others.contains(&context) {
            others.push(context);
        }
    }
    let own = listing::list(cluster, client, &kinds, &namespaces);
    if repositories.is_empty() {
        let mut listed = vec![own.await?];
        // An address that could not be read may still be used elsewhere.
        let reason = if source.is_none() {
            Some((
                DeliveryGapReason::Unavailable,
                "the address of the source is unknown",
            ))
        } else if matches!(target.kind.as_str(), "HelmChart" | "ExternalArtifact") {
            None
        } else {
            Some((
                DeliveryGapReason::NotReported,
                "the source names no address that can be compared",
            ))
        };
        listed.extend(others.into_iter().map(|context| {
            skipped(
                context,
                reason
                    .map(|(reason, text)| (reason, format!("{context} was not searched: {text}."))),
            )
        }));
        return Ok(listed);
    }
    let (read, unread) = others.split_at(others.len().min(MAX_CONTEXTS));
    // Collected first, as in `listing::list`, so the read stays `Send`.
    let elsewhere: Vec<_> = read
        .iter()
        .map(|context| {
            listing::list_other(context, connect((*context).clone()), &kinds, &namespaces)
        })
        .collect();
    let (own, elsewhere) = tokio::join!(own, bounded_join_all(elsewhere, CONCURRENT_CONTEXTS));
    let mut listed = vec![own?];
    for other in elsewhere {
        listed.push(other?);
    }
    listed.extend(unread.iter().map(|context| {
        skipped(
            context,
            Some((
                DeliveryGapReason::Truncated,
                format!("{context} was not searched: at most {MAX_CONTEXTS} other contexts are."),
            )),
        )
    }));
    Ok(listed)
}

fn skipped(cluster: &str, gap: Option<(DeliveryGapReason, String)>) -> Listed {
    Listed {
        nodes: Vec::new(),
        coverage: SourceContextCoverage {
            cluster: cluster.to_string(),
            state: if gap.is_some() {
                SourceCoverageState::Incomplete
            } else {
                SourceCoverageState::NotSearched
            },
            gaps: gap
                .into_iter()
                .map(|(reason, message)| DeliveryGap {
                    reason,
                    message,
                    object: None,
                })
                .collect(),
        },
    }
}

/// States what was read, and never that nothing uses the source while a gap remains. `contexts`
/// counts those with a consumer, also when the list was cut before it.
fn conclude(found: &mut SourceConsumers, contexts: usize) {
    let incomplete = found
        .coverage
        .iter()
        .any(|context| context.state == SourceCoverageState::Incomplete);
    found.complete = found.gaps.is_empty() && !found.coverage.is_empty() && !incomplete;
    let count = |count: usize, noun: &str| match count {
        1 => format!("1 {noun}"),
        _ => format!("{count} {noun}s"),
    };
    let read = found
        .coverage
        .iter()
        .filter(|context| context.state != SourceCoverageState::NotSearched)
        .count();
    found.summary = match (found.total, found.complete) {
        _ if found.identity == DeliveryIdentity::Replaced => {
            "The source you opened was replaced, so its consumers were not looked up.".into()
        }
        (0, true) => format!("No consumers in the {} read.", count(read, "context")),
        (0, false) => "Coverage is incomplete, so consumers cannot be ruled out.".into(),
        (total, complete) => {
            let text = format!(
                "{} in {}.",
                count(total, "consumer"),
                count(contexts, "context")
            );
            if complete {
                text
            } else {
                format!("{text} Coverage is incomplete, so there may be more.")
            }
        }
    };
}
