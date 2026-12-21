use super::{
    Api, AppError, BackendCancellationRegistry, ClusterAccess, FiniteRead, State, diagnostic_field,
    event_timestamp, list_params, summarize_event_at,
};
use crate::models::{AppErrorKind, WorkspaceEvent, WorkspaceEvents};
use k8s_openapi::api::core::v1::Event;

const PAGE_LIMIT: u32 = 500;

pub async fn list_workspace_events(
    cluster_context: String,
    namespace: Option<String>,
    uid: Option<String>,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<WorkspaceEvents, AppError> {
    FiniteRead::new("list_workspace_events")
        .label("context", &cluster_context)
        .label("namespace", namespace.as_deref().unwrap_or("<cluster>"))
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            async move {
                validate_namespace(namespace.as_deref())?;
                let mut params = list_params().limit(PAGE_LIMIT);
                if let Some(uid) = &uid {
                    if uid.trim().is_empty() || uid.contains([',', '=', '\\']) {
                        return Err(AppError::new(
                            "Invalid involved object UID",
                            AppErrorKind::Validation,
                        ));
                    }
                    params = params.fields(&format!("involvedObject.uid={uid}"));
                }
                let access = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?;
                let client = access.read_client(&cluster_context).await?;
                let api: Api<Event> = match namespace {
                    Some(ns) => Api::namespaced(client, &ns),
                    None => Api::all(client),
                };
                let page = api.list(&params).await.map_err(AppError::from)?;
                Ok(workspace_page(
                    page.items,
                    page.metadata.continue_.as_deref(),
                    &cluster_context,
                    uid.as_deref(),
                ))
            },
            |page| vec![diagnostic_field("rows", page.items.len())],
        )
        .await
}

fn validate_namespace(namespace: Option<&str>) -> Result<(), AppError> {
    if let Some(ns) = namespace
        && (ns.is_empty()
            || ns.len() > 63
            || ns.starts_with('-')
            || ns.ends_with('-')
            || !ns
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'))
    {
        return Err(AppError::new(
            "Invalid event namespace",
            AppErrorKind::Validation,
        ));
    }
    Ok(())
}

fn workspace_page(
    mut events: Vec<Event>,
    continuation: Option<&str>,
    cluster: &str,
    uid: Option<&str>,
) -> WorkspaceEvents {
    let limit = PAGE_LIMIT as usize;
    let partial = continuation.is_some_and(|token| !token.is_empty()) || events.len() > limit;
    events.truncate(limit);
    if let Some(uid) = uid {
        events.retain(|event| event.involved_object.uid.as_deref() == Some(uid));
    }
    events.sort_by_cached_key(|event| std::cmp::Reverse(event_timestamp(event)));
    let now = chrono::Utc::now();
    let items = events
        .into_iter()
        .map(|event| {
            let summary = summarize_event_at(&event, Some(now));
            let target = event.involved_object;
            WorkspaceEvent {
                event: summary,
                cluster: cluster.to_owned(),
                api_version: target.api_version,
                kind: target.kind,
                namespace: target.namespace,
                name: target.name,
                uid: target.uid.filter(|value| !value.trim().is_empty()),
            }
        })
        .collect();
    WorkspaceEvents { items, partial }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn blank_scope_cannot_widen_to_all_namespaces() {
        for ns in ["", "  ", "\t"] {
            assert_eq!(
                validate_namespace(Some(ns)).unwrap_err().kind,
                AppErrorKind::Validation
            );
        }
        validate_namespace(None).unwrap();
        validate_namespace(Some("tenant")).unwrap();
    }

    #[test]
    fn target_identity_never_falls_back_to_event_metadata() {
        let event: Event = serde_json::from_value(json!({
            "metadata":{"namespace":"default","uid":"event-id","name":"event"},
            "involvedObject":{"apiVersion":"v1","kind":"Node","name":"worker"},
            "reportingComponent":"controller","lastTimestamp":"2026-01-02T03:04:05Z"
        }))
        .unwrap();
        let page = workspace_page(vec![event], Some("next"), "east", None);
        assert!(page.partial);
        let row = &page.items[0];
        assert_eq!(row.cluster, "east");
        assert_eq!(row.api_version.as_deref(), Some("v1"));
        assert_eq!(row.kind.as_deref(), Some("Node"));
        assert_eq!(row.name.as_deref(), Some("worker"));
        assert_eq!((row.namespace.as_ref(), row.uid.as_ref()), (None, None));
        assert_eq!(row.event.namespace.as_deref(), Some("default"));
        assert_eq!(row.event.source, "controller");
        assert_eq!(
            row.event.last_seen_at.as_deref(),
            Some("2026-01-02T03:04:05+00:00")
        );
    }

    #[test]
    fn exact_uid_excludes_missing_and_recreated_targets() {
        let mut event = Event::default();
        let mut events = vec![event.clone()];
        for uid in ["old", "new"] {
            event.involved_object.uid = Some(uid.into());
            events.push(event.clone());
        }
        let page = workspace_page(events, Some(""), "west", Some("new"));
        assert!(!page.partial);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].uid.as_deref(), Some("new"));
    }

    #[test]
    fn oversized_response_is_truncated_and_marked_partial() {
        let page = workspace_page(vec![Event::default(); 501], None, "west", None);
        assert!(page.partial);
        assert_eq!(page.items.len(), 500);
    }
}
