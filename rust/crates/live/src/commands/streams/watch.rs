use super::{
    kinds::{api_resource_from_kind, normalize_resource_kind},
    registry::StreamBroadcaster,
};
use crate::{
    commands::{ClusterAccess, ClusterLiveStore, WatchOrigin},
    models::{ResourceWatchStart, StreamStatus, WatchResourceKey, WatchResourceTarget},
};
use futures_util::StreamExt;
use k8s_openapi::api::core::v1::Event;
use kube::{
    Client,
    api::{Api, DynamicObject, WatchEvent, WatchParams},
    core::Status,
};
use std::time::Duration;
use tokio::time::Instant;

pub(super) const WATCH_TIMEOUT_SECS: u32 = 30;
const RECONNECT_INTERVAL: Duration = Duration::from_secs(2);

/// Reconnects at once when the connection lasted, so a dropped watch does not
/// hide changes. Connections that keep failing start at most once per interval.
async fn pace_reconnect(started: Instant) {
    tokio::time::sleep(RECONNECT_INTERVAL.saturating_sub(started.elapsed())).await;
}

async fn watch_client(
    access: &ClusterAccess,
    cluster_context: &str,
    broadcaster: &StreamBroadcaster,
) -> Option<Client> {
    loop {
        match access.stream_client(cluster_context).await {
            Ok(client) => return Some(client),
            Err(err) => {
                if !broadcaster.error(err.message) {
                    return None;
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    }
}

fn report_forbidden_watch(
    broadcaster: &StreamBroadcaster,
    key: &WatchResourceKey,
    namespaced: bool,
) {
    let scope = if namespaced {
        key.namespace.as_ref().map_or_else(
            || "in all namespaces".to_string(),
            |namespace| format!("in namespace {namespace}"),
        )
    } else {
        "at cluster scope".to_string()
    };
    broadcaster.status(
        StreamStatus::Forbidden,
        format!(
            "{} {scope}: watch access denied. Readable resources will refresh periodically.",
            key.resource_kind.kind
        ),
    );
}

fn event_action<K>(event: &WatchEvent<K>) -> String {
    match event {
        WatchEvent::Added(_) => "added",
        WatchEvent::Modified(_) => "modified",
        WatchEvent::Deleted(_) => "deleted",
        WatchEvent::Bookmark(_) => "bookmark",
        WatchEvent::Error(_) => "error",
    }
    .to_string()
}

fn watch_status_message(status: &Status) -> String {
    let reason = if status.reason.is_empty() {
        "unknown"
    } else {
        &status.reason
    };
    let message = if status.message.is_empty() {
        "Kubernetes watch returned an error"
    } else {
        &status.message
    };

    match status.code {
        0 => format!("Kubernetes watch error ({reason}): {message}"),
        code => format!("Kubernetes watch error {code} ({reason}): {message}"),
    }
}

fn reset_resource_version_for_error<K>(
    resource_version: &mut String,
    event: &WatchEvent<K>,
) -> Option<String> {
    let WatchEvent::Error(status) = event else {
        return None;
    };
    if status.code == 410 {
        *resource_version = "0".to_string();
    }
    Some(watch_status_message(status))
}

fn reset_resource_version_for_api_error(resource_version: &mut String, error: &kube::Error) {
    if matches!(error, kube::Error::Api(status) if status.code == 410) {
        *resource_version = "0".to_string();
    }
}

/// A watch reset to "0" replays every object to its current subscribers, so a
/// later subscriber can no longer rely on its own version.
fn forget_position_after_reset(broadcaster: &StreamBroadcaster, resource_version: &str) {
    if resource_version == "0" {
        broadcaster.forget_position();
    }
}

fn dynamic_event_target(
    cluster_context: &str,
    kind: &str,
    event: &WatchEvent<DynamicObject>,
) -> WatchResourceTarget {
    let object = match event {
        WatchEvent::Added(object) | WatchEvent::Modified(object) | WatchEvent::Deleted(object) => {
            Some(object)
        }
        WatchEvent::Bookmark(_) | WatchEvent::Error(_) => None,
    };

    WatchResourceTarget {
        cluster: cluster_context.to_string(),
        kind: kind.to_string(),
        namespace: object.and_then(|object| object.metadata.namespace.clone()),
        name: object.and_then(|object| object.metadata.name.clone()),
    }
}

pub(super) fn watch_resource_version<K: kube::Resource>(event: &WatchEvent<K>) -> Option<String> {
    match event {
        WatchEvent::Added(object) | WatchEvent::Modified(object) | WatchEvent::Deleted(object) => {
            object.meta().resource_version.clone()
        }
        WatchEvent::Bookmark(bookmark) => Some(bookmark.metadata.resource_version.clone()),
        WatchEvent::Error(_) => None,
    }
}

pub(super) fn scoped_dynamic_api(
    client: Client,
    key: &WatchResourceKey,
    namespaced: bool,
    api_resource: &kube::api::ApiResource,
) -> Api<DynamicObject> {
    if !namespaced {
        return Api::all_with(client, api_resource);
    }
    match key.namespace.as_deref() {
        Some(namespace) if !namespace.is_empty() => {
            Api::namespaced_with(client, namespace, api_resource)
        }
        _ => Api::all_with(client, api_resource),
    }
}

pub(super) async fn run_resource_watch(
    access: ClusterAccess,
    cluster_context: String,
    start: ResourceWatchStart,
    broadcaster: StreamBroadcaster,
    live_store: ClusterLiveStore,
) {
    let ResourceWatchStart {
        key,
        resource_version,
    } = start;
    let normalized_kind = match normalize_resource_kind(&key.resource_kind) {
        Ok(kind) => kind,
        Err(err) => {
            broadcaster.error(err.message);
            return;
        }
    };
    let api_resource = match api_resource_from_kind(&normalized_kind) {
        Ok(api_resource) => api_resource,
        Err(err) => {
            broadcaster.error(err.message);
            return;
        }
    };
    let namespaced = normalized_kind.namespaced.unwrap_or(true);
    let kind_label = normalized_kind.kind.clone();
    // The first connection starts at the version of the rows the caller shows,
    // so it delivers every change after them and replays nothing. Later
    // connections resume from the last event, and a 410 resets to "0".
    let mut resource_version = resource_version.unwrap_or_else(|| "0".to_string());
    let resource_version = &mut resource_version;
    // The version after which this watch has delivered every change, for the
    // live store to order events against cached lists. Bookmarks do not move
    // it, so it stays at or before any list a delivered event updated.
    let mut position: Option<String> = None;

    'watch: loop {
        let Some(client) = watch_client(&access, &cluster_context, &broadcaster).await else {
            return;
        };
        let api = scoped_dynamic_api(client, &key, namespaced, &api_resource);
        let params = WatchParams::default().timeout(WATCH_TIMEOUT_SECS);
        let watch_started = Instant::now();
        let resumed = *resource_version != "0";
        // A connection at "0" replays objects out of order and omits deletions.
        // A resumed connection continues from the last event, so it keeps the
        // position; after a replay, the version it resumes at starts one.
        if *resource_version == "0" {
            position = None;
        } else if position.is_none() {
            position = Some(resource_version.clone());
        }

        match api.watch(&params, resource_version).await {
            Ok(stream) => {
                if !broadcaster.status(StreamStatus::Connected, format!("Watching {kind_label}")) {
                    return;
                }
                let mut stream = stream.boxed();
                loop {
                    let Some(event) = stream.next().await else {
                        // Kubernetes ends watches normally at timeoutSeconds. Resume from
                        // the last version without reporting an outage.
                        pace_reconnect(watch_started).await;
                        continue 'watch;
                    };
                    match event {
                        Ok(WatchEvent::Error(status)) | Err(kube::Error::Api(status))
                            if status.code == 403 =>
                        {
                            report_forbidden_watch(&broadcaster, &key, namespaced);
                            return;
                        }
                        Ok(event) => {
                            if let Some(message) =
                                reset_resource_version_for_error(resource_version, &event)
                            {
                                forget_position_after_reset(&broadcaster, resource_version);
                                if !broadcaster.error(message) {
                                    return;
                                }
                                break;
                            }
                            let event_version = watch_resource_version(&event);
                            if let Some(next_resource_version) = &event_version {
                                resource_version.clone_from(next_resource_version);
                            }
                            if matches!(event, WatchEvent::Bookmark(_)) {
                                broadcaster.advance(event_version);
                                continue;
                            }
                            let target =
                                dynamic_event_target(&cluster_context, &kind_label, &event);
                            // Before the notice, so a read it triggers sees the change.
                            live_store.apply_watch_event(
                                access.source_key(),
                                &cluster_context,
                                &normalized_kind,
                                WatchOrigin {
                                    namespace: key.namespace.as_deref(),
                                    position: position.as_deref(),
                                },
                                &event,
                            );
                            if position.is_some() {
                                position.clone_from(&event_version);
                            }
                            if !broadcaster.resource_changed(
                                target,
                                event_action(&event),
                                event_version,
                            ) {
                                return;
                            }
                        }
                        Err(err) => {
                            reset_resource_version_for_api_error(resource_version, &err);
                            forget_position_after_reset(&broadcaster, resource_version);
                            if !broadcaster.error(err.to_string()) {
                                return;
                            }
                            break;
                        }
                    }
                }
            }
            Err(err) => {
                if matches!(&err, kube::Error::Api(status) if status.code == 403) {
                    report_forbidden_watch(&broadcaster, &key, namespaced);
                    return;
                }
                reset_resource_version_for_api_error(resource_version, &err);
                forget_position_after_reset(&broadcaster, resource_version);
                if !broadcaster.error(err.to_string()) {
                    return;
                }
            }
        }

        if !broadcaster.status(
            StreamStatus::Reconnecting,
            format!("Reconnecting {kind_label}"),
        ) {
            return;
        }
        // An expired version cannot be resumed, so start over without waiting.
        // The connection from "0" is paced, which bounds a server that keeps expiring.
        if !(resumed && *resource_version == "0") {
            pace_reconnect(watch_started).await;
        }
    }
}

fn event_target(
    cluster_context: &str,
    kind: &str,
    name: &str,
    namespace: Option<&str>,
) -> WatchResourceTarget {
    WatchResourceTarget {
        cluster: cluster_context.to_string(),
        kind: kind.to_string(),
        namespace: namespace.map(ToString::to_string),
        name: Some(name.to_string()),
    }
}

fn reset_event_watch_version(resource_version: &mut String, status: &Status) {
    // An internal storage error can make replaying the same revision fail again.
    // Starting at zero lets the watch build a fresh snapshot.
    if matches!(status.code, 410 | 500) {
        *resource_version = "0".to_string();
    }
}

pub(super) async fn run_event_watch(
    access: ClusterAccess,
    cluster_context: String,
    kind: String,
    name: String,
    namespace: Option<String>,
    broadcaster: StreamBroadcaster,
) {
    let field_selector = match namespace.as_deref() {
        Some(ns) => format!(
            "involvedObject.kind={kind},involvedObject.name={name},involvedObject.namespace={ns}",
        ),
        None => format!("involvedObject.kind={kind},involvedObject.name={name}"),
    };
    let mut resource_version = "0".to_string();

    loop {
        let Some(client) = watch_client(&access, &cluster_context, &broadcaster).await else {
            return;
        };
        let api: Api<Event> = if let Some(namespace) = &namespace {
            Api::namespaced(client, namespace)
        } else {
            Api::all(client)
        };
        let params = WatchParams::default()
            .fields(&field_selector)
            .timeout(WATCH_TIMEOUT_SECS);
        let watch_started = Instant::now();

        match api.watch(&params, &resource_version).await {
            Ok(stream) => {
                if !broadcaster.status(StreamStatus::Connected, "Watching events".to_string()) {
                    return;
                }
                let mut stream = stream.boxed();
                while let Some(event) = stream.next().await {
                    match event {
                        Ok(WatchEvent::Error(status)) | Err(kube::Error::Api(status)) => {
                            reset_event_watch_version(&mut resource_version, &status);
                            if !broadcaster.error(watch_status_message(&status)) {
                                return;
                            }
                            break;
                        }
                        Ok(event) => {
                            if let Some(next_resource_version) = watch_resource_version(&event) {
                                resource_version = next_resource_version;
                            }
                            if matches!(event, WatchEvent::Bookmark(_)) {
                                continue;
                            }
                            if !broadcaster.events_changed(
                                event_target(&cluster_context, &kind, &name, namespace.as_deref()),
                                event_action(&event),
                            ) {
                                return;
                            }
                        }
                        Err(err) => {
                            if !broadcaster.error(err.to_string()) {
                                return;
                            }
                            break;
                        }
                    }
                }
            }
            Err(err) => {
                if let kube::Error::Api(status) = &err {
                    reset_event_watch_version(&mut resource_version, status);
                }
                if !broadcaster.error(err.to_string()) {
                    return;
                }
            }
        }

        if !broadcaster.status(
            StreamStatus::Reconnecting,
            "Reconnecting events".to_string(),
        ) {
            return;
        }
        pace_reconnect(watch_started).await;
    }
}

#[cfg(test)]
#[path = "watch_reconnect_tests.rs"]
mod reconnect_tests;

#[cfg(test)]
#[path = "watch_renewal_tests.rs"]
mod renewal_tests;

#[cfg(test)]
#[path = "watch_start_tests.rs"]
mod start_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use http::{Request, Response, header::CONTENT_TYPE};
    use kube::{api::ApiResource, client::Body};
    use serde_json::json;

    fn watch_error_response() -> Response<Body> {
        let line = serde_json::to_vec(&json!({
            "type": "ERROR",
            "object": {
                "apiVersion": "v1",
                "kind": "Status",
                "status": "Failure",
                "reason": "Expired",
                "message": "too old resource version",
                "code": 410
            }
        }))
        .expect("watch event");
        Response::builder()
            .status(200)
            .header(CONTENT_TYPE, "application/json")
            .body(Body::from([line, vec![b'\n']].concat()))
            .expect("response")
    }

    #[test]
    fn non_gone_error_preserves_resource_version() {
        let event = WatchEvent::<DynamicObject>::Error(Box::new(Status {
            code: 403,
            reason: "Forbidden".to_string(),
            message: "watch is forbidden".to_string(),
            ..Status::default()
        }));
        let mut resource_version = "55".to_string();

        assert!(reset_resource_version_for_error(&mut resource_version, &event).is_some());
        assert_eq!(resource_version, "55");
    }

    #[test]
    fn http_gone_resets_version_without_matching_error_text() {
        for (code, expected) in [(410, "0"), (403, "55")] {
            let mut version = "55".to_string();
            let error = kube::Error::Api(Box::new(Status {
                code,
                message: "410 Gone text must not control recovery".into(),
                ..Status::default()
            }));
            reset_resource_version_for_api_error(&mut version, &error);
            assert_eq!(version, expected);
        }
    }

    #[tokio::test]
    async fn gone_response_resets_and_reconnects_from_zero() {
        let (service, mut handle) = tower_test::mock::pair::<Request<Body>, Response<Body>>();
        let client = Client::new(service, "default");
        let resource = ApiResource {
            group: String::new(),
            version: "v1".to_string(),
            api_version: "v1".to_string(),
            kind: "ConfigMap".to_string(),
            plural: "configmaps".to_string(),
        };
        let api: Api<DynamicObject> = Api::namespaced_with(client, "e2e-watch", &resource);
        let operation = async move {
            let mut resource_version = "55".to_string();
            for _ in 0..2 {
                let stream = api
                    .watch(
                        &WatchParams::default().timeout(WATCH_TIMEOUT_SECS),
                        &resource_version,
                    )
                    .await
                    .expect("watch response");
                let event = stream
                    .boxed()
                    .next()
                    .await
                    .expect("watch item")
                    .expect("decoded event");
                assert!(reset_resource_version_for_error(&mut resource_version, &event).is_some());
            }
            resource_version
        };
        let responder = async move {
            let (first, send) = handle.next_request().await.expect("first watch");
            assert!(
                first
                    .uri()
                    .query()
                    .unwrap_or_default()
                    .contains("resourceVersion=55")
            );
            send.send_response(watch_error_response());
            let (second, send) = handle.next_request().await.expect("reconnect watch");
            assert!(
                second
                    .uri()
                    .query()
                    .unwrap_or_default()
                    .contains("resourceVersion=0")
            );
            send.send_response(watch_error_response());
        };

        let (resource_version, ()) = tokio::join!(operation, responder);

        assert_eq!(resource_version, "0");
    }
}
