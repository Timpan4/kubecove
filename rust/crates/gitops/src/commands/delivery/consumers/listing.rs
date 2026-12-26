//! Lists the kinds that can use a source in one context, and records what could not be listed.
use super::node::{Node, read};
use crate::models::{
    AppError, AppErrorKind, DeliveryGap, DeliveryGapReason, SourceContextCoverage,
    SourceCoverageState,
};
use kube::api::{Api, ApiResource, DynamicObject, ListParams, ObjectList};
use kubecove_kube::commands::ListClient;
use kubecove_kube::commands::discover_resources;
use kubecove_kube::commands::helpers::validate_api_resource;
use kubecove_kube::commands::list_projection::bounded_join_all;
use std::collections::BTreeSet;
use std::future::Future;
use std::time::Duration;

const PAGE_SIZE: u32 = 500;
/// Pages read of one kind in one context.
const MAX_PAGES: usize = 4;
const CONCURRENT_LISTS: usize = 4;
/// Namespaces of one kind read at a time, so at most 16 lists are open in one context.
const CONCURRENT_NAMESPACES: usize = 4;
/// Namespaces read when a list across all of them is denied.
const MAX_NAMESPACES: usize = 20;
/// A context besides the source's own may be unreachable. It must not hold up the others.
const CONTEXT_TIMEOUT: Duration = Duration::from_secs(20);

/// A kind that can use the source: its API group and name.
pub(super) type Kind = (&'static str, &'static str);

pub(super) struct Listed {
    pub(super) nodes: Vec<Node>,
    pub(super) coverage: SourceContextCoverage,
}

/// What is missing from the list of one kind.
enum Shortfall {
    /// Denied across all namespaces. Holds the namespaces that were read and those also denied.
    Denied(Vec<String>, Vec<String>),
    Truncated,
    Failed,
}

/// Another context than the source's own. Only cancellation is an error.
pub(super) async fn list_other(
    cluster: &str,
    connect: impl Future<Output = Result<ListClient, AppError>>,
    kinds: &[Kind],
    namespaces: &[String],
) -> Result<Listed, AppError> {
    let read = async {
        let client = connect.await?;
        list(cluster, &client, kinds, namespaces).await
    };
    let failure = match tokio::time::timeout(CONTEXT_TIMEOUT, read).await {
        Ok(Ok(listed)) => return Ok(listed),
        Ok(Err(error)) if error.kind == AppErrorKind::Cancelled => return Err(error),
        Ok(Err(error)) => match error.kind {
            AppErrorKind::CredentialUnavailable => "its sign-in has to be renewed",
            AppErrorKind::Forbidden => "access was denied",
            _ => "it could not be reached",
        },
        Err(_) => "it did not answer in time",
    };
    let reason = if failure == "access was denied" {
        DeliveryGapReason::Denied
    } else {
        DeliveryGapReason::Unavailable
    };
    let gap = gap(reason, format!("Nothing was read in {cluster}: {failure}."));
    Ok(Listed {
        nodes: Vec::new(),
        coverage: coverage(cluster, vec![gap]),
    })
}

pub(super) async fn list(
    cluster: &str,
    client: &ListClient,
    kinds: &[Kind],
    namespaces: &[String],
) -> Result<Listed, AppError> {
    let groups: BTreeSet<&str> = kinds.iter().map(|(group, _)| *group).collect();
    let groups: Vec<_> = groups.into_iter().collect();
    let discovered = discover_resources(client.client(), &groups).await?;
    let mut gaps: Vec<_> = discovered
        .unavailable_versions
        .iter()
        .filter(|version| {
            version
                .split_once('/')
                .is_some_and(|(group, _)| groups.contains(&group))
        })
        .map(|version| {
            gap(
                DeliveryGapReason::Unavailable,
                format!("{cluster} did not answer for {version}, so its kinds were not read."),
            )
        })
        .collect();
    // A kind the cluster does not serve has no objects.
    let served: Vec<_> = discovered
        .resources
        .into_iter()
        .map(|(resource, _)| resource)
        .filter(|resource| {
            kinds
                .iter()
                .any(|(group, kind)| resource.group == *group && resource.kind == *kind)
        })
        .collect();
    // Collected first: a lazy iterator held across the await would keep the read from being `Send`.
    let lists: Vec<_> = served
        .iter()
        .map(|resource| list_kind(cluster, client, resource, namespaces))
        .collect();
    let reads = bounded_join_all(lists, CONCURRENT_LISTS).await;
    let mut nodes = Vec::new();
    // Kinds that miss the same thing share one gap.
    let mut missing: Vec<(DeliveryGapReason, String, Vec<&str>)> = Vec::new();
    for (resource, read) in served.iter().zip(reads) {
        let (found, shortfall) = read?;
        nodes.extend(found);
        let Some(shortfall) = shortfall else {
            continue;
        };
        let (reason, what) = describe(shortfall);
        match missing
            .iter_mut()
            .find(|(known, text, _)| *known == reason && *text == what)
        {
            Some((.., kinds)) => kinds.push(&resource.kind),
            None => missing.push((reason, what, vec![&resource.kind])),
        }
    }
    gaps.extend(missing.into_iter().map(|(reason, what, kinds)| {
        gap(reason, format!("{cluster}: {} {what}", kinds.join(", ")))
    }));
    nodes.sort_by_cached_key(|node| super::node::key(&node.object));
    nodes.dedup_by_key(|node| super::node::key(&node.object));
    Ok(Listed {
        nodes,
        coverage: coverage(cluster, gaps),
    })
}

fn describe(shortfall: Shortfall) -> (DeliveryGapReason, String) {
    match shortfall {
        Shortfall::Denied(read, denied) => {
            let mut text = "cannot be listed across all namespaces.".to_string();
            if !read.is_empty() {
                text = format!("{text} Only read in {}.", read.join(", "));
            }
            if !denied.is_empty() {
                text = format!("{text} Also denied in {}.", denied.join(", "));
            }
            (DeliveryGapReason::Denied, text)
        }
        Shortfall::Truncated => (
            DeliveryGapReason::Truncated,
            format!(
                "were cut after {} objects. The rest were not read.",
                PAGE_SIZE as usize * MAX_PAGES
            ),
        ),
        Shortfall::Failed => (
            DeliveryGapReason::Unavailable,
            "could not be read completely.".to_string(),
        ),
    }
}

fn gap(reason: DeliveryGapReason, message: String) -> DeliveryGap {
    DeliveryGap {
        reason,
        message,
        object: None,
    }
}

fn coverage(cluster: &str, gaps: Vec<DeliveryGap>) -> SourceContextCoverage {
    SourceContextCoverage {
        cluster: cluster.to_string(),
        state: if gaps.is_empty() {
            SourceCoverageState::Complete
        } else {
            SourceCoverageState::Incomplete
        },
        gaps,
    }
}

async fn list_kind(
    cluster: &str,
    client: &ListClient,
    resource: &ApiResource,
    namespaces: &[String],
) -> Result<(Vec<Node>, Option<Shortfall>), AppError> {
    validate_api_resource(resource)?;
    let all = Api::all_with(client.client().clone(), resource);
    let mut nodes = Vec::new();
    match pages(cluster, client, resource, &all, &mut nodes).await {
        Ok(complete) => return Ok((nodes, (!complete).then_some(Shortfall::Truncated))),
        Err(error) if error.kind == AppErrorKind::Forbidden => {}
        Err(error) => return failed(error).map(|shortfall| (nodes, Some(shortfall))),
    }
    let mut read = Vec::new();
    let mut denied = Vec::new();
    let reads: Vec<_> = namespaces
        .iter()
        .take(MAX_NAMESPACES)
        .map(|namespace| {
            let api = Api::namespaced_with(client.client().clone(), namespace, resource);
            async move {
                let mut nodes = Vec::new();
                let complete = pages(cluster, client, resource, &api, &mut nodes).await;
                (namespace, nodes, complete)
            }
        })
        .collect();
    for (namespace, found, complete) in bounded_join_all(reads, CONCURRENT_NAMESPACES).await {
        nodes.extend(found);
        match complete {
            Ok(true) => read.push(namespace.clone()),
            Ok(false) => return Ok((nodes, Some(Shortfall::Truncated))),
            Err(error) if error.kind == AppErrorKind::Forbidden => denied.push(namespace.clone()),
            Err(error) => return failed(error).map(|shortfall| (nodes, Some(shortfall))),
        }
    }
    Ok((nodes, Some(Shortfall::Denied(read, denied))))
}

/// Cancellation and an expired sign-in end the whole read.
fn failed(error: AppError) -> Result<Shortfall, AppError> {
    match error.kind {
        AppErrorKind::Cancelled | AppErrorKind::CredentialUnavailable => Err(error),
        _ => Ok(Shortfall::Failed),
    }
}

/// Reads up to `MAX_PAGES` pages. `false` when more remain.
async fn pages(
    cluster: &str,
    client: &ListClient,
    resource: &ApiResource,
    api: &Api<DynamicObject>,
    nodes: &mut Vec<Node>,
) -> Result<bool, AppError> {
    let mut params = ListParams::default().limit(PAGE_SIZE);
    for _ in 0..MAX_PAGES {
        // `list_dynamic` leaves out the spec, which holds the references.
        let list: ObjectList<DynamicObject> = client.list(api, &params).await?;
        nodes.extend(
            list.items
                .into_iter()
                .map(|object| read(cluster, &resource.api_version, &resource.kind, object)),
        );
        match list.metadata.continue_.filter(|token| !token.is_empty()) {
            Some(token) => params = params.continue_token(&token),
            None => return Ok(true),
        }
    }
    Ok(false)
}
