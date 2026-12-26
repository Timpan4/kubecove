use super::*;
use crate::backend::{discovered_key, live_data, scoped_keys};
use kubecove_lib::commands::list_projection::bounded_join_all;

/// Commands one read sends at a time, the connections a browser opens to one HTTP/1.1 host.
/// The server spreads each list over its own requests to the cluster, so this stays below
/// `commands::MAX_LIST_CONCURRENCY`.
const CONCURRENT_COMMANDS: usize = 6;

pub(super) async fn inventory(
    remote: Arc<RemoteConnectionStore>,
    scope: Scope,
    kinds: &[&str],
    refresh: bool,
) -> Result<ScopeResult, AppError> {
    let mut warnings = Vec::new();
    let discovered = if kinds == CLUSTER_KINDS {
        Vec::new()
    } else {
        match invoke::<Vec<DiscoveredResourceKind>>(
            remote.clone(),
            "list_resource_kinds",
            json!({"clusterContext":scope.context}),
        )
        .await
        {
            Ok(kinds) => kinds,
            Err(error) => {
                warnings.push(format!("Custom Resources: {}", error.message));
                Vec::new()
            }
        }
    };
    // Each kind's lists go in one request, which the server spreads over its namespaces.
    let typed = kinds
        .iter()
        .map(|kind| scoped_keys(&scope.namespaces, typed_watch_key(kind)))
        .collect::<Vec<_>>();
    let custom = discovered
        .iter()
        .map(|kind| scoped_keys(&scope.namespaces, discovered_key(kind, None)))
        .collect::<Vec<_>>();
    if refresh {
        let keys = typed.iter().chain(&custom).flatten().collect::<Vec<_>>();
        let _: Value = invoke(
            remote.clone(),
            "refresh_resource_cache",
            json!({"clusterContext":scope.context,"keys":keys,"namespaces":scope.namespaces}),
        )
        .await?;
    }
    let lists: Vec<_> = typed
        .iter()
        .chain(&custom)
        .map(|keys| list_keys(remote.clone(), &scope.context, keys))
        .collect();
    let (namespaces, mut lists) = futures_util::join!(
        invoke(
            remote.clone(),
            "list_namespaces",
            json!({"clusterContext":scope.context}),
        ),
        bounded_join_all(lists, CONCURRENT_COMMANDS),
    );
    let custom_lists = lists.split_off(typed.len());
    let namespaces = match namespaces {
        Ok(rows) => rows,
        Err(error) if error.kind == AppErrorKind::Forbidden => {
            warnings.push(format!("Namespaces: {}", error.message));
            Vec::new()
        }
        Err(error) => return Err(error),
    };
    let mut result = ScopeResult {
        namespaces,
        warnings,
        ..ScopeResult::default()
    };
    for (keys, list) in typed.into_iter().zip(lists) {
        append_lists(&mut result, &scope, keys, list?);
    }
    for (keys, list) in custom.into_iter().zip(custom_lists) {
        match list {
            Ok(list) => append_lists(&mut result, &scope, keys, list),
            Err(error) => {
                let kind = &keys[0].resource_kind.kind;
                result.warnings.push(format!("{kind}: {}", error.message));
                let failed = keys.iter();
                let failed = failed.map(|key| crate::backend::FailedList::new(key, &error));
                result.failed.extend(failed);
            }
        }
    }
    Ok(result)
}

async fn list_keys(
    remote: Arc<RemoteConnectionStore>,
    context: &str,
    keys: &[WatchResourceKey],
) -> Result<ResourceScopeResult, AppError> {
    let requests: Vec<_> = keys.iter().map(key_request).collect();
    invoke(
        remote,
        "list_resource_scope",
        json!({"clusterContext":context,"requests":requests}),
    )
    .await
}

/// Adds the lists of one kind's `keys`, which differ only in namespace. A
/// denied one adds its warning and leaves the others' rows.
fn append_lists(
    result: &mut ScopeResult,
    scope: &Scope,
    keys: Vec<WatchResourceKey>,
    list: ResourceScopeResult,
) {
    result.resources.extend(list.resources);
    for key in keys {
        let same = |request: &ResourceListRequest| request.namespace == key.namespace;
        if let Some(failure) = list.failures.iter().find(|failure| same(&failure.request)) {
            let warning = live_data::list_warning(scope, &key, &failure.error.message);
            result.warnings.push(warning);
            let failed = crate::backend::FailedList::new(&key, &failure.error);
            result.failed.push(failed);
            continue;
        }
        if let Some(version) = (list.resource_versions.iter()).find(|list| same(&list.request)) {
            result.versions.insert(
                live_data::watch_signature(&key),
                version.resource_version.clone(),
            );
        }
        result.listed.push(crate::backend::Listed {
            context: scope.context.clone(),
            key,
        });
    }
}

/// Lists one request with `list_resource_scope`, the command whose result carries the
/// list version. A forbidden request comes back as an error, as `list_resources` reported it.
pub(super) async fn list_request(
    remote: Arc<RemoteConnectionStore>,
    context: &str,
    request: ResourceListRequest,
) -> Result<VersionedList<ResourceSummary>, AppError> {
    let scope: ResourceScopeResult = invoke(
        remote,
        "list_resource_scope",
        json!({"clusterContext":context,"requests":[request]}),
    )
    .await?;
    if let Some(failure) = scope.failures.into_iter().next() {
        return Err(failure.error);
    }
    Ok(VersionedList {
        items: scope.resources,
        resource_version: scope
            .resource_versions
            .into_iter()
            .next()
            .map(|version| version.resource_version),
    })
}

/// The request a view's watch key lists. A key with a complete discovered kind lists
/// that custom resource kind, as the local backend does.
pub(super) fn key_request(key: &WatchResourceKey) -> ResourceListRequest {
    let kind = &key.resource_kind;
    match (&kind.group, &kind.version, &kind.api_version, &kind.plural) {
        (Some(group), Some(version), Some(api_version), Some(plural)) => discovered_request(
            DiscoveredResourceKind {
                group: group.clone(),
                version: version.clone(),
                api_version: api_version.clone(),
                plural: plural.clone(),
                kind: kind.kind.clone(),
                namespaced: kind.namespaced.unwrap_or(true),
                short_names: Vec::new(),
            },
            key.namespace.clone(),
        ),
        _ => typed_request(&kind.kind, key.namespace.clone()),
    }
}

fn typed_request(kind: &str, namespace: Option<String>) -> ResourceListRequest {
    ResourceListRequest {
        kind: Some(kind.into()),
        resource_kind: None,
        namespace,
    }
}

fn discovered_request(
    kind: DiscoveredResourceKind,
    namespace: Option<String>,
) -> ResourceListRequest {
    ResourceListRequest {
        kind: None,
        resource_kind: Some(kind),
        namespace,
    }
}

/// The watch key a view uses for a typed kind. Its list version is stored under it.
fn typed_watch_key(kind: &str) -> WatchResourceKey {
    WatchResourceKey {
        resource_kind: WatchResourceKind {
            kind: kind.into(),
            group: None,
            version: None,
            api_version: None,
            plural: None,
            namespaced: Some(!CLUSTER_KINDS.contains(&kind)),
        },
        namespace: None,
    }
}

/// The Argo CD and Flux objects of one context.
pub(super) async fn gitops(
    remote: Arc<RemoteConnectionStore>,
    context: String,
) -> Result<GitOpsInventory, AppError> {
    let args = json!({"clusterContext":context});
    let mut inventory = GitOpsInventory::default();
    // As in the native read, a failed list keeps the others and lands in `list_error`.
    let mut errors = Vec::new();
    let [applications, app_sets, projects] =
        crate::gitops::ARGO_KINDS.map(|(kind, plural)| crate::gitops::argo_watch_key(kind, plural));
    // As in the native read, both providers and their lists are read side by side,
    // and the results are applied in a fixed order, so errors keep theirs.
    let argo = async {
        if !invoke::<bool>(remote.clone(), "detect_argocd", args.clone()).await? {
            return Ok(None);
        }
        Ok(Some(futures_util::join!(
            invoke::<VersionedList<ArgoApplicationSummary>>(
                remote.clone(),
                "list_argocd_applications",
                args.clone(),
            ),
            invoke::<VersionedList<ArgoApplicationSetSummary>>(
                remote.clone(),
                "list_argocd_appsets",
                args.clone(),
            ),
            invoke::<VersionedList<ArgoAppProjectSummary>>(
                remote.clone(),
                "list_argocd_appprojects",
                args.clone(),
            ),
        )))
    };
    let flux = async {
        let flux: FluxDetectionSummary =
            invoke(remote.clone(), "detect_flux", args.clone()).await?;
        if !flux.detected {
            return Ok(None);
        }
        let reads: Vec<_> = flux
            .kinds
            .into_iter()
            .map(|kind| {
                let key = crate::gitops::flux_watch_key(&kind);
                let read = invoke::<VersionedList<FluxResourceSummary>>(
                    remote.clone(),
                    "list_flux_resources",
                    json!({"clusterContext":context,"resourceKind":kind}),
                );
                async move { (key, read.await) }
            })
            .collect();
        Ok(Some(bounded_join_all(reads, CONCURRENT_COMMANDS).await))
    };
    let (argo, flux) = futures_util::join!(argo, flux);
    match argo {
        Ok(Some((application_list, app_set_list, project_list))) => {
            inventory.argo = Some(match application_list {
                Ok(list) => inventory.keep(&applications, list),
                Err(error) => {
                    errors.push(error);
                    Vec::new()
                }
            });
            match app_set_list {
                Ok(list) => inventory.app_sets = inventory.keep(&app_sets, list),
                Err(error) => errors.push(error),
            }
            match project_list {
                Ok(list) => inventory.projects = inventory.keep(&projects, list),
                Err(error) => errors.push(error),
            }
        }
        Ok(None) => {}
        Err(error) => errors.push(error),
    }
    match flux {
        Ok(Some(lists)) => {
            let mut rows = Vec::new();
            for (key, list) in lists {
                match list {
                    Ok(list) => rows.extend(inventory.keep(&key, list)),
                    Err(error) => errors.push(error),
                }
            }
            inventory.flux = Some(rows);
        }
        Ok(None) => {}
        Err(error) => errors.push(error),
    }
    crate::backend::inventory::with_list_errors(inventory, errors)
}
