use super::*;
use crate::backend::{discovered_key, live_data, scoped_keys};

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
    let namespaces = match invoke(
        remote.clone(),
        "list_namespaces",
        json!({"clusterContext":scope.context}),
    )
    .await
    {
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
    for keys in typed {
        let list = list_keys(remote.clone(), &scope.context, &keys).await?;
        append_lists(&mut result, &scope, keys, list);
    }
    for keys in custom {
        match list_keys(remote.clone(), &scope.context, &keys).await {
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
