//! Bounded lists of Argo CD and Flux objects that record what could not be read.
use crate::commands::helpers::validate_api_resource;
use crate::models::{AppError, AppErrorKind, DeliveryObjectRef, GitOpsReadGap, GitOpsReadOutcome};
use kube::Client;
use kube::api::{Api, ApiResource, DynamicObject, ListParams};
use kubecove_kube::commands::discover_resources;
use kubecove_kube::commands::list_projection::bounded_join_all;

const PAGE_SIZE: u32 = 500;
/// Pages read of one kind.
const MAX_PAGES: usize = 4;
const CONCURRENT_LISTS: usize = 4;
/// Namespaces read when a list across all of them is denied.
const MAX_NAMESPACES: usize = 20;

/// The objects of one kind. A kind the cluster does not serve has none.
pub(super) struct Listed {
    pub(super) kind: String,
    pub(super) api_version: String,
    pub(super) objects: Vec<DynamicObject>,
    /// Empty when nothing is missing.
    pub(super) gaps: Vec<GitOpsReadGap>,
}

/// Lists every served kind in `kinds`, given as API group and name. `namespaces` are read where a
/// list across all namespaces is denied. Only cancellation and an expired sign-in are errors.
pub(super) async fn list(
    client: &Client,
    kinds: &[(&str, &str)],
    namespaces: &[String],
) -> Result<(Vec<Listed>, Vec<GitOpsReadGap>), AppError> {
    let mut groups: Vec<&str> = kinds.iter().map(|(group, _)| *group).collect();
    groups.sort_unstable();
    groups.dedup();
    let discovered = match discover_resources(client, &groups).await {
        Ok(discovered) => discovered,
        Err(error) => {
            let outcome = outcome(error)?;
            let gap = |group: &&str| GitOpsReadGap {
                permission: format!("discover {group}"),
                namespace: None,
                outcome,
            };
            return Ok((Vec::new(), groups.iter().map(gap).collect()));
        }
    };
    let gaps = discovered
        .unavailable_versions
        .iter()
        .filter(|version| {
            version
                .split_once('/')
                .is_some_and(|(group, _)| groups.contains(&group))
        })
        .map(|version| GitOpsReadGap {
            permission: format!("discover {version}"),
            namespace: None,
            outcome: GitOpsReadOutcome::Failed,
        })
        .collect();
    let served: Vec<ApiResource> = discovered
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
    let reads: Vec<_> = served
        .iter()
        .map(|resource| list_kind(client, resource, namespaces))
        .collect();
    let mut listed = Vec::new();
    for read in bounded_join_all(reads, CONCURRENT_LISTS).await {
        listed.push(read?);
    }
    Ok((listed, gaps))
}

async fn list_kind(
    client: &Client,
    resource: &ApiResource,
    namespaces: &[String],
) -> Result<Listed, AppError> {
    validate_api_resource(resource)?;
    let permission = format!("list {}.{}", resource.plural, resource.group);
    let mut listed = Listed {
        kind: resource.kind.clone(),
        api_version: resource.api_version.clone(),
        objects: Vec::new(),
        gaps: Vec::new(),
    };
    let all = Api::all_with(client.clone(), resource);
    let Some(gap) = pages(&all, &permission, None, &mut listed.objects).await? else {
        return Ok(listed);
    };
    let denied = gap.outcome == GitOpsReadOutcome::Denied;
    listed.gaps.push(gap);
    if denied {
        for namespace in namespaces.iter().take(MAX_NAMESPACES) {
            let api = Api::namespaced_with(client.clone(), namespace, resource);
            let gap = pages(&api, &permission, Some(namespace), &mut listed.objects).await?;
            listed.gaps.extend(gap);
        }
    }
    Ok(listed)
}

/// Reads up to `MAX_PAGES` pages, and says what is missing.
async fn pages(
    api: &Api<DynamicObject>,
    permission: &str,
    namespace: Option<&String>,
    objects: &mut Vec<DynamicObject>,
) -> Result<Option<GitOpsReadGap>, AppError> {
    let gap = |permission: String, outcome| GitOpsReadGap {
        permission,
        namespace: namespace.cloned(),
        outcome,
    };
    let mut params = ListParams::default().limit(PAGE_SIZE);
    for _ in 0..MAX_PAGES {
        let list = match api.list(&params).await.map_err(AppError::from) {
            Ok(list) => list,
            Err(error) => return Ok(Some(gap(permission.to_owned(), outcome(error)?))),
        };
        objects.extend(list.items);
        match list.metadata.continue_.filter(|token| !token.is_empty()) {
            Some(token) => params = params.continue_token(&token),
            None => return Ok(None),
        }
    }
    let read = PAGE_SIZE as usize * MAX_PAGES;
    Ok(Some(gap(
        format!("{permission} after the first {read}"),
        GitOpsReadOutcome::Failed,
    )))
}

pub(super) fn outcome(error: AppError) -> Result<GitOpsReadOutcome, AppError> {
    match error.kind {
        AppErrorKind::Cancelled | AppErrorKind::CredentialUnavailable => Err(error),
        AppErrorKind::Forbidden => Ok(GitOpsReadOutcome::Denied),
        _ => Ok(GitOpsReadOutcome::Failed),
    }
}

impl Listed {
    pub(super) fn reference(&self, cluster: &str, object: &DynamicObject) -> DeliveryObjectRef {
        DeliveryObjectRef {
            cluster: cluster.to_owned(),
            api_version: Some(self.api_version.clone()),
            kind: self.kind.clone(),
            namespace: object.metadata.namespace.clone(),
            name: object.metadata.name.clone().unwrap_or_default(),
            uid: object.metadata.uid.clone(),
        }
    }
}
