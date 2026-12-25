//! Reviewed Argo CD administration changes, as Plans.
//!
//! Every change goes through the shared Plan engine. A credential is a reference to a Secret in
//! the Argo CD namespace: `credential` reads its value inside the one confirmed write.
mod connections;
mod credential;
mod dependents;
mod projects;
mod secrets;
#[cfg(test)]
mod tests;

use super::access;
use crate::commands::helpers::{extract_owner_ref_summary, flux_operator_owner, git_ops_claims};
use crate::models::{
    AppError, AppErrorKind, GitOpsAdminChange, GitOpsAdminRequest, PlanFailurePolicy,
    PlanItemReviewState, PlanKind, PlanObjectRef, PlanPreview, YamlEncoding,
};
use connections::Connection;
use futures_util::FutureExt;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::Client;
use kubecove_kube::commands::plan::{PlanItemMeta, PlanReviewStore, PlanReviewer};

/// External Secrets Operator sets it also when it leaves no owner reference.
const EXTERNAL_SECRETS_MANAGED: &str = "reconcile.external-secrets.io/managed";
/// Helm sets it on everything that a release installs.
const HELM_NAME: &str = "meta.helm.sh/release-name";

pub(super) async fn preview(
    request: GitOpsAdminRequest,
    reviews: &PlanReviewStore,
) -> Result<PlanPreview, AppError> {
    let mut reviewer = Box::pin(PlanReviewer::begin(
        reviews,
        &request.cluster_context,
        request.kubeconfig_env_var.as_deref(),
        PlanKind::GitOpsAdministration,
        PlanFailurePolicy::Stop,
        YamlEncoding::default(),
    ))
    .await?;
    let namespace = request.namespace.as_str();
    require_access(&reviewer.client(), namespace).await?;
    let guarded = namespace.to_owned();
    reviewer.guard(Box::new(move |client: Client| {
        let namespace = guarded.clone();
        async move { require_access(&client, &namespace).await }.boxed()
    }));

    Box::pin(add(&mut reviewer, namespace, &request.change)).await?;
    let input = serde_json::to_vec(&request)
        .map_err(|error| AppError::new(error.to_string(), AppErrorKind::Serialization))?;
    reviewer.complete(reviews, &input)
}

async fn add(
    plan: &mut PlanReviewer,
    namespace: &str,
    change: &GitOpsAdminChange,
) -> Result<(), AppError> {
    match change {
        GitOpsAdminChange::RegisterRepository {
            name,
            url,
            repository_type,
            credential,
        } => {
            connections::register_repository(
                plan,
                namespace,
                name,
                url,
                repository_type,
                credential.as_ref(),
            )
            .await
        }
        GitOpsAdminChange::RegisterDestination {
            name,
            server,
            credential,
        } => connections::register_destination(plan, namespace, name, server, credential).await,
        GitOpsAdminChange::RotateRepositoryCredential { target, credential } => {
            connections::rotate(plan, namespace, Connection::Repository, target, credential).await
        }
        GitOpsAdminChange::RotateDestinationCredential { target, credential } => {
            connections::rotate(plan, namespace, Connection::Destination, target, credential).await
        }
        GitOpsAdminChange::RemoveRepository { target } => {
            connections::remove(plan, namespace, Connection::Repository, target).await
        }
        GitOpsAdminChange::RemoveDestination { target } => {
            connections::remove(plan, namespace, Connection::Destination, target).await
        }
        GitOpsAdminChange::CreateProject { name, settings } => {
            projects::create(plan, namespace, name, settings).await
        }
        GitOpsAdminChange::EditProject {
            target,
            resource_version,
            settings,
        } => projects::edit(plan, namespace, target, resource_version, settings).await,
        GitOpsAdminChange::RemoveProject { target } => {
            projects::remove(plan, namespace, target).await
        }
    }
}

/// Runs before anything is read, and again when the user confirms.
async fn require_access(client: &Client, namespace: &str) -> Result<(), AppError> {
    let access = access::argo(client, namespace).await;
    if access.allowed {
        return Ok(());
    }
    let reason = access
        .reason
        .unwrap_or_else(|| format!("Administration needs {}.", access.required_permission));
    Err(AppError::new(reason, AppErrorKind::Forbidden))
}

fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(message, AppErrorKind::Validation)
}

/// Adds an item that is never sent, and shows its reason for the whole Plan.
fn refuse(plan: &mut PlanReviewer, target: PlanObjectRef, reason: String, meta: PlanItemMeta) {
    plan.block(reason.clone());
    plan.note(target, PlanItemReviewState::Blocked, reason, meta);
}

/// Who would undo a direct change to an object.
struct Owner {
    name: String,
    /// Absent when the object does not name its owner.
    object: Option<PlanObjectRef>,
}

impl Owner {
    fn new(api_version: &str, kind: &str, namespace: Option<String>, name: String) -> Self {
        let shown = namespace.as_ref().map_or_else(
            || format!("{kind} {name}"),
            |namespace| format!("{kind} {namespace}/{name}"),
        );
        Self {
            name: shown,
            object: Some(PlanObjectRef {
                api_version: api_version.to_owned(),
                kind: kind.to_owned(),
                namespace,
                name,
            }),
        }
    }

    fn of(metadata: &ObjectMeta, group: &str, kind: &str) -> Option<Self> {
        if let Some((api_version, kind, namespace, name)) = flux_operator_owner(metadata) {
            return Some(Self::new(api_version, kind, namespace, name));
        }
        if let Some(claim) = git_ops_claims(metadata, group, kind)
            .claims
            .into_iter()
            .next()
        {
            let api_version = match claim.kind {
                "Kustomization" => "kustomize.toolkit.fluxcd.io/v1",
                "HelmRelease" => "helm.toolkit.fluxcd.io/v2",
                _ => "argoproj.io/v1alpha1",
            };
            return Some(Self::new(
                api_version,
                claim.kind,
                claim.namespace,
                claim.name,
            ));
        }
        if let Some(owner) = extract_owner_ref_summary(metadata) {
            return Some(Self::new(
                &owner.api_version,
                &owner.kind,
                metadata.namespace.clone(),
                owner.name,
            ));
        }
        // An owner that is not named as the controller can still delete or reset the object.
        if let Some(owner) = metadata.owner_references.iter().flatten().next() {
            return Some(Self::new(
                &owner.api_version,
                &owner.kind,
                metadata.namespace.clone(),
                owner.name.clone(),
            ));
        }
        if let Some(name) = metadata
            .annotations
            .as_ref()
            .and_then(|all| all.get(HELM_NAME))
        {
            return Some(Self {
                name: format!("Helm release {name}"),
                object: None,
            });
        }
        metadata
            .labels
            .as_ref()
            .and_then(|labels| labels.get(EXTERNAL_SECRETS_MANAGED))
            .filter(|managed| *managed == "true")
            .map(|_| Self {
                name: "An ExternalSecret".into(),
                object: None,
            })
    }

    fn reason(&self) -> String {
        format!(
            "{} manages this object and would undo the change. Change it there.",
            self.name
        )
    }
}
