mod evidence;
mod payload;
mod resolve;
mod resource_action;
mod source;
mod validation;

#[cfg(feature = "bench-support")]
pub use validation::benchmark_verify_kubernetes_application_identity;

use evidence::{ensure_no_operation, verify_active_operation, verify_recorded_sync};
use payload::{application_path, connected_payload, kubernetes_sync_payload};
use resolve::{request_connection, required_cluster_context, resolve_request};
use resource_action::{read_resource_action, verify_resource_action};
use source::application_retry;
use validation::{
    ensure_kubernetes_transport_action, fallback_allowed, fallback_context, valid,
    verify_application_identity, verify_kubernetes_application_identity,
};

use super::applications::application_api_resource;
use super::connected::{ConnectedArgo, api_delete, api_get, api_post};
use super::scope::{ConnectionLease, acquire_connection_lease};
use super::session::{
    OperationSession, ReviewedCluster, SessionSnapshot, consume, ensure_unexpired, issue, peek,
};
use super::transport::{api_post_action, api_refresh, unconfirmed_write};
use crate::commands::ClusterAccess;
use crate::models::AppErrorKind;
#[cfg(test)]
use crate::models::ArgoApplicationRef;
use crate::models::{
    AppError, ArgoOperationConfirmation, ArgoOperationPreflight, ArgoOperationRequest,
    ArgoOperationResult,
};
use kube::{
    Client,
    api::{Api, ApiResource, Patch, PatchParams},
    core::DynamicObject,
};
use serde_json::{Value, json};
use std::sync::Arc;

pub async fn preflight_argo_operation(
    request: ArgoOperationRequest,
    store: crate::runtime::State<'_, super::ArgoConnectionStore>,
) -> Result<ArgoOperationPreflight, AppError> {
    preflight_argo_operation_for_store(&store, request).await
}

async fn preflight_argo_operation_for_store(
    store: &super::ArgoConnectionStore,
    request: ArgoOperationRequest,
) -> Result<ArgoOperationPreflight, AppError> {
    valid(&request)?;
    let access = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?;
    let mut kubernetes = None;
    let mut reviewed_cluster = None;
    if request.transport == "kubernetes" {
        ensure_kubernetes_transport_action(&request.action)?;
        let (client, fingerprint) = access
            .preview_client_bound(fallback_context(&request)?)
            .await?;
        fallback_allowed(&client, &request).await?;
        kubernetes = Some(client);
        reviewed_cluster = Some(ReviewedCluster {
            source_key: access.source_key().to_owned(),
            fingerprint,
        });
    }
    let mut resolved = resolve_request(store, &access, kubernetes.as_ref(), &request).await?;
    let mut resource_action_definition = None;
    if resolved.request.action == "resourceAction" {
        let connection = request_connection(
            store,
            &access,
            &resolved.request,
            resolved.request.application.workspace_id.as_deref(),
        )?;
        let action = read_resource_action(&connection, &resolved.request).await?;
        resolved.request.resource_action_parameters = action.parameters;
        resource_action_definition = Some(action.definition);
    }
    let (session_id, session) = issue(
        &store.sessions,
        resolved.request,
        resolved.connection_generation,
        resolved.connection_instance_id,
        resource_action_definition,
        reviewed_cluster,
    )?;
    Ok(ArgoOperationPreflight {
        allowed: true,
        transport: session.transport,
        action: session.request.action.clone(),
        reason: None,
        session_id: Some(session_id),
        expires_at: Some(session.expires_at),
        reviewed_request: Some(session.request),
        sync_options: resolved.sync_options,
        recorded_sync: resolved.recorded_sync,
        active_operation: resolved.active_operation,
    })
}

/// The reviewed Application, and a client bound to the connection its review read.
struct KubernetesTarget {
    client: Client,
    resource: ApiResource,
    uid: String,
}

async fn lease_connection(
    store: &super::ArgoConnectionStore,
    session: &OperationSession,
    connection: Arc<ConnectedArgo>,
    source_key: &str,
) -> Result<ConnectionLease, AppError> {
    let connection_id = session.connection_id.as_deref().ok_or_else(|| {
        AppError::new("Argo CD connection required", AppErrorKind::ArgoConnection)
    })?;
    let cluster_context = required_cluster_context(&session.request)?;
    let generation = session.connection_generation.as_deref().ok_or_else(|| {
        AppError::new(
            "Argo CD connection was replaced",
            AppErrorKind::ArgoOperationUnavailable,
        )
    })?;
    let instance_id = session.connection_instance_id.as_deref().ok_or_else(|| {
        AppError::new(
            "Argo CD connection was replaced",
            AppErrorKind::ArgoOperationUnavailable,
        )
    })?;
    acquire_connection_lease(
        store,
        connection_id,
        connection,
        cluster_context,
        session.workspace_id.as_deref(),
        source_key,
        generation,
        instance_id,
    )
    .await
}

fn reject_reviewed_operation(
    store: &super::session::SessionStore,
    reviewed: SessionSnapshot,
    error: AppError,
) -> AppError {
    match consume(store, reviewed) {
        // The same confirmation arrived twice and the other one went ahead, so the failed check can
        // be its result.
        Err(replayed) if replayed.kind == AppErrorKind::Transport => replayed,
        _ => before_submission(error),
    }
}

/// A read that failed before the write leaves nothing unconfirmed, so it must not carry a kind
/// that says so.
fn before_submission(error: AppError) -> AppError {
    match error.kind {
        AppErrorKind::Network
        | AppErrorKind::Transport
        | AppErrorKind::Serialization
        | AppErrorKind::Internal
        | AppErrorKind::Session
        | AppErrorKind::Cancelled => AppError::new(
            format!("Nothing was submitted. {}", error.message),
            AppErrorKind::ArgoConnection,
        ),
        _ => error,
    }
}

async fn run_connected_operation(
    store: &super::ArgoConnectionStore,
    reviewed: SessionSnapshot,
    connection: Arc<ConnectedArgo>,
    access: &ClusterAccess,
) -> Result<ArgoOperationResult, AppError> {
    let lease =
        match lease_connection(store, &reviewed.session, connection, access.source_key()).await {
            Ok(lease) => lease,
            Err(error) => return Err(reject_reviewed_operation(&store.sessions, reviewed, error)),
        };
    // Waiting for the lease can take a while, so the review is checked only once it is held.
    if let Err(error) = verify_connected_review(&lease.connection, &reviewed.session).await {
        return Err(reject_reviewed_operation(&store.sessions, reviewed, error));
    }
    let request = consume(&store.sessions, reviewed)?.request;
    let path = match request.action.as_str() {
        "refresh" => application_path(&request.application, &[], Some("normal")),
        "hardRefresh" => application_path(&request.application, &[], Some("hard")),
        "sync" | "retry" => application_path(&request.application, &["sync"], None),
        "rollback" => application_path(&request.application, &["rollback"], None),
        "terminate" => application_path(&request.application, &["operation"], None),
        "resourceAction" => {
            application_path(&request.application, &["resource", "actions", "v2"], None)
        }
        _ => {
            return Err(AppError::new(
                "operation is not allowlisted",
                AppErrorKind::ArgoOperationUnavailable,
            ));
        }
    };
    let value = if request.action == "refresh" || request.action == "hardRefresh" {
        api_refresh(&lease.connection, &path).await?
    } else if request.action == "terminate" {
        api_delete(&lease.connection, &path).await?
    } else if request.action == "resourceAction" {
        api_post_action(&lease.connection, &path, connected_payload(&request)?).await?
    } else {
        api_post(&lease.connection, &path, connected_payload(&request)?).await?
    };
    accepted("connected", value)
}

async fn run_argo_operation_for_store(
    store: &super::ArgoConnectionStore,
    confirmation: ArgoOperationConfirmation,
) -> Result<ArgoOperationResult, AppError> {
    if confirmation.confirmation != confirmation.session_id {
        return Err(AppError::new(
            "operation confirmation does not match reviewed session",
            AppErrorKind::ArgoOperationUnavailable,
        ));
    }
    let reviewed = peek(&store.sessions, &confirmation.session_id, None)?;
    valid(&reviewed.session.request)?;
    let access =
        match ClusterAccess::resolve(reviewed.session.request.kubeconfig_env_var.as_deref()) {
            Ok(access) => access,
            Err(error) => return Err(reject_reviewed_operation(&store.sessions, reviewed, error)),
        };
    if reviewed.session.request.transport == "connected" {
        let connection = request_connection(
            store,
            &access,
            &reviewed.session.request,
            reviewed.session.workspace_id.as_deref(),
        );
        return match connection {
            Ok(connection) => run_connected_operation(store, reviewed, connection, &access).await,
            Err(error) => Err(reject_reviewed_operation(&store.sessions, reviewed, error)),
        };
    }
    let target = match verify_kubernetes_review(&reviewed.session, &access).await {
        Ok(target) => target,
        Err(error) => return Err(reject_reviewed_operation(&store.sessions, reviewed, error)),
    };
    let session = consume(&store.sessions, reviewed)?;
    kubernetes_operation(target, session.request, session.expires_at).await
}

pub async fn run_argo_operation(
    confirmation: ArgoOperationConfirmation,
    store: crate::runtime::State<'_, super::ArgoConnectionStore>,
) -> Result<ArgoOperationResult, AppError> {
    run_argo_operation_for_store(&store, confirmation).await
}

async fn verify_connected_review(
    connection: &ConnectedArgo,
    session: &OperationSession,
) -> Result<(), AppError> {
    let request = &session.request;
    let current = api_get(
        connection,
        &application_path(&session.application, &[], None),
    )
    .await?;
    let mut expected = session.application.clone();
    if request.action == "terminate" {
        // A running operation keeps updating its Application, so the start time binds it.
        expected.resource_version = None;
    }
    verify_application_identity(&current, &expected)?;
    match request.action.as_str() {
        "sync" | "rollback" => ensure_no_operation(&current),
        "terminate" => verify_active_operation(&current, request),
        "retry" => verify_recorded_sync(&current, request),
        "resourceAction" => {
            verify_resource_action(
                connection,
                request,
                session.resource_action_definition.as_ref(),
            )
            .await
        }
        _ => Ok(()),
    }
}

/// Every check and the write itself use one client, built from the connection that was reviewed.
async fn verify_kubernetes_review(
    session: &OperationSession,
    access: &ClusterAccess,
) -> Result<KubernetesTarget, AppError> {
    let request = &session.request;
    let context = fallback_context(request)?;
    let reviewed = session.reviewed_cluster.as_ref().ok_or_else(|| {
        AppError::new(
            "this review was made in another session; review the operation again",
            AppErrorKind::ArgoOperationUnavailable,
        )
    })?;
    if access.source_key() != reviewed.source_key {
        return Err(AppError::new(
            "kubeconfig source changed since operation review",
            AppErrorKind::ArgoOperationUnavailable,
        ));
    }
    let client = access
        .confirmed_operation_client_bound(context, &reviewed.fingerprint)
        .await?;
    fallback_allowed(&client, request).await?;
    let resource = application_api_resource(&client).await?;
    let current = Api::<DynamicObject>::namespaced_with(
        client.clone(),
        request.application.namespace.as_deref().expect("validated"),
        &resource,
    )
    .get(&request.application.name)
    .await?;
    verify_kubernetes_application_identity(&current, &session.application)?;
    match request.action.as_str() {
        "sync" => ensure_no_operation(&current.data)?,
        "retry" => verify_recorded_sync(&current.data, request)?,
        _ => {}
    }
    let uid = current.metadata.uid.ok_or_else(|| {
        AppError::new(
            "Application UID unavailable during operation revalidation",
            AppErrorKind::ArgoOperationUnavailable,
        )
    })?;
    Ok(KubernetesTarget {
        client,
        resource,
        uid,
    })
}

fn accepted(transport: &str, operation: Value) -> Result<ArgoOperationResult, AppError> {
    Ok(ArgoOperationResult {
        accepted: true,
        transport: transport.into(),
        message: "Argo CD accepted operation".into(),
        operation: Some(operation),
    })
}

/// The API server's own refusal is definite. Anything else can follow a stored change, and so can
/// the answer of a gateway, whose JSON may carry no `code`.
fn patch_error(error: kube::Error) -> AppError {
    let definite = match &error {
        kube::Error::Api(status) => (400..500).contains(&status.code) && status.code != 408,
        kube::Error::Auth(_) | kube::Error::BuildRequest(_) => true,
        _ => crate::models::never_sent(&error),
    };
    let error = AppError::from(error);
    if definite {
        error
    } else {
        unconfirmed_write(&error)
    }
}

async fn kubernetes_operation(
    target: KubernetesTarget,
    request: ArgoOperationRequest,
    expires_at: u64,
) -> Result<ArgoOperationResult, AppError> {
    ensure_kubernetes_transport_action(&request.action)?;
    let KubernetesTarget {
        client,
        resource,
        uid,
    } = target;
    let api = Api::<DynamicObject>::namespaced_with(
        client,
        request.application.namespace.as_deref().expect("validated"),
        &resource,
    );
    let current = api
        .get(&request.application.name)
        .await
        .map_err(|error| before_submission(error.into()))?;
    if current.metadata.uid.as_deref() != Some(uid.as_str()) {
        return Err(AppError::new(
            "Application identity changed before Kubernetes operation",
            AppErrorKind::ArgoOperationUnavailable,
        ));
    }
    verify_kubernetes_application_identity(&current, &request.application)?;
    let mut metadata = json!({
        "resourceVersion": request.resource_version.clone().expect("validated")
    });
    metadata["uid"] = Value::String(uid);
    let patch = match request.action.as_str() {
        "refresh" | "hardRefresh" => {
            metadata["annotations"] = json!({"argocd.argoproj.io/refresh":if request.action == "hardRefresh" { "hard" } else { "normal" }});
            json!({"metadata":metadata})
        }
        "sync" | "retry" => {
            ensure_no_operation(&current.data)?;
            let mut operation = json!({"sync":kubernetes_sync_payload(&request)?});
            if let Some(retry) = application_retry(&current.data) {
                operation["retry"] = retry;
            }
            json!({"metadata":metadata,"operation":operation})
        }
        _ => {
            return Err(AppError::new(
                "operation unavailable in Kubernetes fallback",
                AppErrorKind::ArgoOperationUnavailable,
            ));
        }
    };
    ensure_unexpired(expires_at)?;
    api.patch(
        &request.application.name,
        &PatchParams::default(),
        &Patch::Merge(&patch),
    )
    .await
    .map_err(patch_error)?;
    Ok(ArgoOperationResult {
        accepted: true,
        transport: "kubernetes".into(),
        message: "Kubernetes-authorized fallback accepted; Argo RBAC not evaluated".into(),
        operation: None,
    })
}

#[cfg(test)]
#[path = "operations_execution_tests.rs"]
mod execution_tests;

#[cfg(test)]
mod connected_tests;

#[cfg(test)]
mod fake_argo;

#[cfg(test)]
mod sync_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod kubernetes_transport_gate_tests {
    use super::validation::{KUBERNETES_TRANSPORT_ACTIONS, ensure_kubernetes_transport_action};
    use crate::models::AppErrorKind;

    #[test]
    fn kubernetes_transport_allows_only_fallback_actions() {
        for action in KUBERNETES_TRANSPORT_ACTIONS {
            assert!(ensure_kubernetes_transport_action(action).is_ok());
        }
        for action in ["rollback", "terminate", "resourceAction", ""] {
            let error = ensure_kubernetes_transport_action(action).unwrap_err();
            assert_eq!(error.kind, AppErrorKind::ArgoOperationUnavailable);
        }
    }
}
