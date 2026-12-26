//! The reviewed direct change. It reads the target set again, and once more when the Plan starts.
use super::draft::Draft;
use super::live::{Reader, merge_patch};
use super::{Prepared, RetireWrite, Server, bytes, prepare, server, summary, title};
use crate::commands::{
    ArgoConnectionStore, BackendCancellationRegistry, ClusterAccess, FiniteRead,
};
use crate::models::{
    AppError, AppErrorKind, DefinitionIssueSeverity, DefinitionRequest, DefinitionReview,
    DefinitionReviewRequest, PlanFailurePolicy, PlanItemOrigin, PlanItemReviewState, PlanKind,
    PlanOperation, YamlEncoding,
};
use crate::runtime::State;
use kube::Client;
use kubecove_kube::commands::plan::{PlanItemMeta, PlanReviewStore, PlanReviewer};
use serde_json::json;
use std::sync::Arc;

const STORED: &str = "Kubernetes stores the definition. The controller acts on it afterwards, and this does not wait for it.";

pub async fn review_gitops_definition(
    request: DefinitionReviewRequest,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    reviews: State<'_, PlanReviewStore>,
    connections: State<'_, ArgoConnectionStore>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<DefinitionReview, AppError> {
    let DefinitionReviewRequest {
        definition,
        target_digest,
    } = request;
    FiniteRead::new("review_gitops_definition")
        .label("context", &definition.cluster_context)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            Box::pin(async move {
                let access = ClusterAccess::resolve(definition.kubeconfig_env_var.as_deref())?;
                let server = server(&definition, &connections, access.source_key())?;
                review(definition, &target_digest, server, &reviews).await
            }),
            |review| summary(&review.definition),
        )
        .await
}

async fn review(
    request: DefinitionRequest,
    target_digest: &str,
    server: Option<Server>,
    reviews: &PlanReviewStore,
) -> Result<DefinitionReview, AppError> {
    // First, so that an earlier review is gone whatever this one finds.
    let mut reviewer = PlanReviewer::begin(
        reviews,
        &request.cluster_context,
        request.kubeconfig_env_var.as_deref(),
        PlanKind::GitOpsDefinition,
        PlanFailurePolicy::Stop,
        YamlEncoding::Yaml,
    )
    .await?;
    let reader = Reader {
        client: reviewer.client(),
    };
    let prepared = prepare(&reader, server.as_ref(), &request).await?;
    if prepared.preview.target_digest != target_digest {
        return Err(AppError::new(
            "The affected objects changed since the preview. Preview the change again.",
            AppErrorKind::Validation,
        ));
    }
    if let Some(reason) = &prepared.preview.direct_blocked_reason {
        return Err(AppError::new(reason.clone(), AppErrorKind::Validation));
    }
    write(&mut reviewer, &prepared).await?;
    for notice in confirmation_notices(&prepared.preview)? {
        reviewer.notice(notice);
    }
    if !prepared.preview.partial.is_empty() {
        reviewer.notice(
            "The preview is partial. Read what was not compared before you apply the change."
                .into(),
        );
    }
    let input = bytes(&json!([prepared.preview.input_digest, target_digest]))?;
    guard(&mut reviewer, request, target_digest.to_owned(), server);
    let plan = reviewer.complete(reviews, &input)?;
    Ok(DefinitionReview {
        definition: prepared.preview,
        plan,
    })
}

fn confirmation_notices(
    preview: &crate::models::DefinitionPreview,
) -> Result<Vec<String>, AppError> {
    let mut notices = Vec::new();
    if let Some(retirement) = &preview.retirement {
        let selected = retirement
            .outcomes
            .iter()
            .find(|outcome| outcome.mode == retirement.mode)
            .ok_or_else(|| {
                AppError::new(
                    "Preview the retirement policy again.",
                    AppErrorKind::Validation,
                )
            })?;
        notices.push(format!("{:?}: {}", selected.mode, selected.effect));
        notices.extend(
            selected
                .removed
                .iter()
                .map(|object| format!("Removed: {}", title(object))),
        );
        notices.extend(
            selected
                .retained
                .iter()
                .map(|object| format!("Kept: {}", title(object))),
        );
        notices.extend(
            retirement
                .facts
                .iter()
                .map(|fact| format!("{}: {}", fact.label, fact.value)),
        );
    } else {
        for target in preview
            .targets
            .iter()
            .filter(|target| target.relation == crate::models::DefinitionRelation::Child)
        {
            let mut notice = format!("{:?}: {}", target.effect, title(&target.object));
            if let Some(reason) = &target.reason {
                notice.push_str(" · ");
                notice.push_str(reason);
            }
            notices.push(notice);
        }
        notices.push(STORED.into());
    }
    Ok(notices)
}

/// Items only bind their own object. A tenant or consumer that appeared after the review is not an
/// item, so the whole target set is computed again before the first write. The engine says that
/// nothing was written.
fn guard(
    reviewer: &mut PlanReviewer,
    request: DefinitionRequest,
    target_digest: String,
    server: Option<Server>,
) {
    let request = Arc::new(request);
    reviewer.guard(Box::new(move |client: Client| {
        let (request, server) = (Arc::clone(&request), server.clone());
        let target_digest = target_digest.clone();
        Box::pin(async move {
            let now = prepare(&Reader { client }, server.as_ref(), &request)
                .await
                .map_err(|mut error| {
                    error
                        .message
                        .insert_str(0, "The affected objects could not be checked again. ");
                    error
                })?;
            let reason = if now.preview.target_digest != target_digest {
                "The affected objects changed since the review.".to_owned()
            } else if let Some(blocked) = now.preview.direct_blocked_reason {
                // The first error says more than the summary of all of them.
                let mut issues = now.preview.issues.into_iter();
                let error = issues.find(|issue| issue.severity == DefinitionIssueSeverity::Error);
                format!(
                    "The change no longer passes its checks. {}",
                    error.map_or(blocked, |issue| issue.message)
                )
            } else {
                return Ok(());
            };
            Err(AppError::new(
                format!("{reason} Review the change again."),
                AppErrorKind::Validation,
            ))
        })
    }));
}

async fn write(reviewer: &mut PlanReviewer, prepared: &Prepared) -> Result<(), AppError> {
    for subject in &prepared.subjects {
        let name = title(&subject.draft.reference);
        match (&subject.live, &prepared.retire) {
            (
                Some(live),
                Some(RetireWrite::Delete {
                    propagation,
                    effect,
                }),
            ) => {
                let meta = PlanItemMeta::new(PlanOperation::Delete, effect.clone());
                reviewer
                    .delete(&subject.resource, live, Some(propagation.clone()), meta)
                    .await?;
            }
            (Some(live), Some(RetireWrite::Patch { patch, effect })) => {
                let meta = PlanItemMeta::new(PlanOperation::Edit, effect.clone());
                reviewer
                    .patch(&subject.resource, live, patch.clone(), meta)
                    .await?;
            }
            (Some(live), None) => {
                let patch = merge_patch(live, &subject.draft)?;
                let meta = meta(
                    &subject.draft,
                    PlanOperation::Edit,
                    format!("Change {name}."),
                );
                if patch == json!({}) {
                    let reason = "The draft does not change it.".to_owned();
                    let state = PlanItemReviewState::Unchanged;
                    reviewer.note(subject.draft.reference.clone(), state, reason, meta);
                } else {
                    reviewer.patch(&subject.resource, live, patch, meta).await?;
                }
            }
            (None, _) => {
                let meta = meta(
                    &subject.draft,
                    PlanOperation::Create,
                    format!("Create {name}."),
                );
                reviewer
                    .create(&subject.resource, true, subject.draft.object.clone(), meta)
                    .await?;
            }
        }
    }
    Ok(())
}

fn meta(draft: &Draft, operation: PlanOperation, effect: String) -> PlanItemMeta {
    let mut meta = PlanItemMeta::new(operation, effect);
    meta.origin = Some(PlanItemOrigin {
        path: draft.file.clone(),
        line: None,
    });
    meta
}
