//! Explains one operation for the identity the context signs in as.
//!
//! The API server decides, through a fresh `SelfSubjectAccessReview`. The bindings and roles that
//! were read stand next to that decision as evidence. They never replace it: another authorizer,
//! admission or a change since the read can all differ from what RBAC objects suggest.
mod evidence;

#[cfg(test)]
mod tests;

use super::rbac_review::{
    review_result, target_non_resource_attributes, target_resource_attributes,
};
use super::resources::workload_diagnosis::Reads;
use crate::commands::{BackendCancellationRegistry, ClusterAccess, FiniteRead, diagnostic_field};
use crate::models::{
    AccessExplanation, AccessExplanationRequest, AccessIdentity, AppError, AppErrorKind,
    DeliveryGap, DeliveryGapReason, RbacAccessReviewResult, RbacAccessReviewTarget,
};
use crate::runtime::State;
use chrono::{SecondsFormat, Utc};
use evidence::{Bound, Inventory, Roles};
use k8s_openapi::api::authentication::v1::SelfSubjectReview;
use k8s_openapi::api::authorization::v1::{SelfSubjectAccessReview, SelfSubjectAccessReviewSpec};
use k8s_openapi::api::rbac::v1::{ClusterRole, ClusterRoleBinding, Role, RoleBinding};
use kube::api::{Api, ListParams, PostParams};
use kube::core::NamespaceResourceScope;
use serde::de::DeserializeOwned;

const MAX_OBJECTS: usize = 10_000;

pub async fn get_access_explanation(
    request: AccessExplanationRequest,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<AccessExplanation, AppError> {
    let AccessExplanationRequest {
        cluster_context,
        target,
        kubeconfig_env_var,
    } = request;
    if cluster_context.trim().is_empty() {
        return Err(AppError::new(
            "an access explanation requires an exact context",
            AppErrorKind::Validation,
        ));
    }
    let target = trimmed(target);
    // Rejects an incomplete operation before anything is read.
    target_resource_attributes(&target)?;
    target_non_resource_attributes(&target)?;
    FiniteRead::new("get_access_explanation")
        .label("context", &cluster_context)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            Box::pin(async move {
                let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .read_client(&cluster_context)
                    .await?;
                let mut reads = Reads {
                    client,
                    cluster: cluster_context,
                    namespace: namespace_of(&target).unwrap_or_default().to_string(),
                    gaps: Vec::new(),
                };
                Box::pin(explain(&mut reads, target)).await
            }),
            |explanation| {
                vec![
                    diagnostic_field("decided", explanation.decision.is_some()),
                    diagnostic_field("bindings", explanation.bindings.len()),
                    diagnostic_field("gaps", explanation.gaps.len()),
                ]
            },
        )
        .await
}

/// The reviewed operation and the one compared with rules are the same text.
fn trimmed(target: RbacAccessReviewTarget) -> RbacAccessReviewTarget {
    let text = |value: String| value.trim().to_string();
    let optional = |value: Option<String>| value.map(text).filter(|value| !value.is_empty());
    match target {
        RbacAccessReviewTarget::Resource {
            verb,
            resource,
            api_group,
            namespace,
            subresource,
            name,
        } => RbacAccessReviewTarget::Resource {
            verb: text(verb),
            resource: text(resource),
            api_group: text(api_group),
            namespace: optional(namespace),
            subresource: optional(subresource),
            name: optional(name),
        },
        RbacAccessReviewTarget::NonResource {
            verb,
            non_resource_url,
        } => RbacAccessReviewTarget::NonResource {
            verb: text(verb),
            non_resource_url: text(non_resource_url),
        },
    }
}

fn namespace_of(target: &RbacAccessReviewTarget) -> Option<&str> {
    match target {
        RbacAccessReviewTarget::Resource { namespace, .. } => namespace.as_deref(),
        RbacAccessReviewTarget::NonResource { .. } => None,
    }
}

async fn explain(
    reads: &mut Reads,
    target: RbacAccessReviewTarget,
) -> Result<AccessExplanation, AppError> {
    let decision = decide(reads, &target).await?;
    let identity = identity(reads).await?;
    let before = reads.gaps.len();
    let evidence = match &identity {
        // Without a name no binding can be matched, so RBAC would explain nothing.
        Some(identity) => {
            let inventory = Box::pin(inventory(reads)).await?;
            evidence::find(&reads.cluster, &inventory, identity, &target)
        }
        None => evidence::Evidence::default(),
    };
    let partial = identity.is_none() || reads.gaps.len() > before;
    let summary = evidence::summary(decision.as_ref(), &evidence, partial);
    Ok(AccessExplanation {
        cluster: reads.cluster.clone(),
        read_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        target,
        identity,
        decision,
        summary,
        bindings: evidence.bindings,
        omitted_bindings: evidence.omitted_bindings,
        unbound_roles: evidence.unbound_roles,
        omitted_roles: evidence.omitted_roles,
        gaps: std::mem::take(&mut reads.gaps),
    })
}

/// `None` after a gap. A review that failed is not a denial.
async fn decide(
    reads: &mut Reads,
    target: &RbacAccessReviewTarget,
) -> Result<Option<RbacAccessReviewResult>, AppError> {
    let review = SelfSubjectAccessReview {
        spec: SelfSubjectAccessReviewSpec {
            resource_attributes: target_resource_attributes(target)?,
            non_resource_attributes: target_non_resource_attributes(target)?,
        },
        ..SelfSubjectAccessReview::default()
    };
    let answer = Api::<SelfSubjectAccessReview>::all(reads.client.clone())
        .create(&PostParams::default(), &review)
        .await
        .map_err(AppError::from)
        .and_then(|review| review_result(review.status));
    match answer {
        Ok(decision) => Ok(Some(decision)),
        Err(error) => {
            reads.failed(error, "Fresh decision", None)?;
            Ok(None)
        }
    }
}

async fn identity(reads: &mut Reads) -> Result<Option<AccessIdentity>, AppError> {
    let what = "Signed-in identity";
    let answer = Api::<SelfSubjectReview>::all(reads.client.clone())
        .create(&PostParams::default(), &SelfSubjectReview::default())
        .await;
    let user = match answer {
        Ok(review) => review.status.and_then(|status| status.user_info),
        Err(error) => {
            let error = AppError::from(error);
            if error.kind != AppErrorKind::NotFound {
                reads.failed(error, what, None)?;
                return Ok(None);
            }
            None
        }
    };
    let identity = user.and_then(|user| {
        let username = user.username.filter(|name| !name.is_empty())?;
        Some(AccessIdentity {
            username,
            groups: user.groups.unwrap_or_default(),
        })
    });
    if identity.is_none() {
        reads.gap(
            DeliveryGapReason::NotReported,
            format!("{what}: the API server does not report it."),
            None,
        );
    }
    Ok(identity)
}

/// The namespace of the operation is read on its own, because many users can read only that.
async fn inventory(reads: &mut Reads) -> Result<Inventory, AppError> {
    let bindings = namespaced::<RoleBinding>(reads, "RoleBindings").await?;
    let api = Api::<ClusterRoleBinding>::all(reads.client.clone());
    let cluster_bindings = all(reads, api, ListParams::default(), "ClusterRoleBindings").await?;
    let roles = namespaced::<Role>(reads, "Roles").await?;
    let api = Api::<ClusterRole>::all(reads.client.clone());
    let cluster_roles = all(reads, api, ListParams::default(), "ClusterRoles").await?;

    let mut bound: Vec<Bound> = Vec::new();
    for binding in bindings
        .here
        .items
        .into_iter()
        .chain(bindings.elsewhere.items)
    {
        bound.push(Bound::new(
            "RoleBinding",
            binding.metadata,
            binding.role_ref,
            binding.subjects,
        ));
    }
    for binding in cluster_bindings.items {
        bound.push(Bound::new(
            "ClusterRoleBinding",
            binding.metadata,
            binding.role_ref,
            binding.subjects,
        ));
    }
    let mut index = Roles::new(
        reads.namespace.clone(),
        roles.here.gaps.is_empty(),
        roles.elsewhere.gaps.is_empty(),
        cluster_roles.gaps.is_empty(),
    );
    for role in roles.here.items.into_iter().chain(roles.elsewhere.items) {
        index.add(role.metadata, role.rules);
    }
    for role in cluster_roles.items {
        index.add(role.metadata, role.rules);
    }
    Ok(Inventory {
        bindings: bound,
        namespace_gaps: bindings.here.gaps,
        cluster_gaps: cluster_bindings.gaps,
        roles: index,
    })
}

/// What one list returned, with the gaps that make it incomplete.
struct Found<K> {
    items: Vec<K>,
    gaps: Vec<DeliveryGap>,
}

struct Namespaced<K> {
    here: Found<K>,
    elsewhere: Found<K>,
}

async fn namespaced<K>(reads: &mut Reads, kind: &str) -> Result<Namespaced<K>, AppError>
where
    K: kube::Resource<DynamicType = (), Scope = NamespaceResourceScope>,
    K: Clone + DeserializeOwned + Send,
{
    let every = Api::<K>::all(reads.client.clone());
    if reads.namespace.is_empty() {
        let elsewhere = all(reads, every, ListParams::default(), kind).await?;
        let here = Found {
            items: Vec::new(),
            gaps: Vec::new(),
        };
        return Ok(Namespaced { here, elsewhere });
    }
    let namespace = reads.namespace.clone();
    let own = Api::<K>::namespaced(reads.client.clone(), &namespace);
    let what = format!("{kind} in {namespace}");
    let here = all(reads, own, ListParams::default(), &what).await?;
    let others = ListParams::default().fields(&format!("metadata.namespace!={namespace}"));
    let what = format!("{kind} in other namespaces");
    let elsewhere = all(reads, every, others, &what).await?;
    Ok(Namespaced { here, elsewhere })
}

async fn all<K>(
    reads: &mut Reads,
    api: Api<K>,
    params: ListParams,
    what: &str,
) -> Result<Found<K>, AppError>
where
    K: kube::Resource + Clone + DeserializeOwned + Send,
{
    let before = reads.gaps.len();
    let list = reads.list::<_, K>(api, params, MAX_OBJECTS, what).await?;
    if list.as_ref().is_some_and(|list| !list.complete) {
        reads.gap(
            DeliveryGapReason::Truncated,
            format!("{what}: only the first {MAX_OBJECTS} were read."),
            None,
        );
    }
    Ok(Found {
        items: list.map_or_else(Vec::new, |list| list.items),
        gaps: reads.gaps[before..].to_vec(),
    })
}
