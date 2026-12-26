//! What a Plan's review and run say, in the words of `src/features/plans/plan-model.ts`.

use crate::ui::Tone;
use kubecove_lib::models::{
    AppError, AppErrorKind, PlanItem, PlanItemOutcomeState, PlanItemReviewState, PlanKind,
    PlanObjectRef, PlanOperation, PlanPreview, PlanRun, PlanRunState,
};
use std::collections::BTreeSet;

const REVIEW_ORDER: [PlanItemReviewState; 6] = [
    PlanItemReviewState::Ready,
    PlanItemReviewState::Unchanged,
    PlanItemReviewState::Excluded,
    PlanItemReviewState::Denied,
    PlanItemReviewState::Blocked,
    PlanItemReviewState::Unavailable,
];
const OUTCOME_ORDER: [PlanItemOutcomeState; 8] = [
    PlanItemOutcomeState::Applied,
    PlanItemOutcomeState::Unchanged,
    PlanItemOutcomeState::Excluded,
    PlanItemOutcomeState::Failed,
    PlanItemOutcomeState::Unconfirmed,
    PlanItemOutcomeState::Running,
    PlanItemOutcomeState::Pending,
    PlanItemOutcomeState::NotStarted,
];

fn operation(operation: PlanOperation) -> &'static str {
    match operation {
        PlanOperation::Create => "Create",
        PlanOperation::Apply => "Apply",
        PlanOperation::Edit => "Edit",
        PlanOperation::Restart => "Restart",
        PlanOperation::Pause => "Pause",
        PlanOperation::Resume => "Resume",
        PlanOperation::Rollback => "Roll back",
        PlanOperation::Delete => "Delete",
        PlanOperation::Cordon => "Cordon",
        PlanOperation::Evict => "Evict",
    }
}

pub(super) fn review_state(state: PlanItemReviewState) -> (Tone, &'static str) {
    match state {
        PlanItemReviewState::Ready => (Tone::Success, "Ready"),
        PlanItemReviewState::Unchanged => (Tone::Neutral, "No change"),
        PlanItemReviewState::Excluded => (Tone::Neutral, "Left alone"),
        PlanItemReviewState::Denied => (Tone::Error, "Denied"),
        PlanItemReviewState::Blocked => (Tone::Error, "Blocked"),
        PlanItemReviewState::Unavailable => (Tone::Warning, "Not checked"),
    }
}

pub(super) fn outcome_state(state: PlanItemOutcomeState) -> (Tone, &'static str) {
    match state {
        PlanItemOutcomeState::Pending => (Tone::Neutral, "Waiting"),
        PlanItemOutcomeState::Running => (Tone::Neutral, "In progress"),
        PlanItemOutcomeState::Applied => (Tone::Success, "Applied"),
        PlanItemOutcomeState::Unchanged => (Tone::Neutral, "No change"),
        // The review left it out, by choice or because it was not ready.
        PlanItemOutcomeState::Excluded => (Tone::Neutral, "Not sent"),
        PlanItemOutcomeState::Failed => (Tone::Error, "Failed"),
        PlanItemOutcomeState::Unconfirmed => (Tone::Warning, "Unconfirmed"),
        PlanItemOutcomeState::NotStarted => (Tone::Neutral, "Not started"),
    }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

pub(super) fn object_title(object: &PlanObjectRef) -> String {
    match object.namespace.as_deref().filter(|name| !name.is_empty()) {
        Some(namespace) => format!("{} {namespace}/{}", object.kind, object.name),
        None => format!("{} {}", object.kind, object.name),
    }
}

pub(super) fn item_title(action: PlanOperation, target: &PlanObjectRef) -> String {
    format!("{} {}", operation(action), object_title(target))
}

/// The namespaces a Plan reaches, so the scope is read before the objects are.
pub(super) fn scope<'a>(targets: impl Iterator<Item = &'a PlanObjectRef>) -> String {
    const SHOWN: usize = 3;
    let (mut namespaces, mut cluster_wide) = (BTreeSet::new(), false);
    for target in targets {
        match target.namespace.as_deref().filter(|name| !name.is_empty()) {
            Some(namespace) => {
                namespaces.insert(namespace);
            }
            None => cluster_wide = true,
        }
    }
    let mut parts: Vec<String> = Vec::new();
    if !namespaces.is_empty() {
        let names: Vec<_> = namespaces.iter().take(SHOWN).copied().collect();
        let more = namespaces.len() - names.len();
        let noun = if namespaces.len() == 1 {
            "Namespace"
        } else {
            "Namespaces"
        };
        let more = if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        };
        parts.push(format!("{noun} {}{more}", names.join(", ")));
    }
    if cluster_wide {
        parts.push("Cluster-scoped objects".into());
    }
    if parts.is_empty() {
        return "No objects".into();
    }
    parts.join(" · ")
}

fn ready(preview: &PlanPreview) -> impl Iterator<Item = &PlanItem> {
    preview
        .items
        .iter()
        .filter(|item| item.review == PlanItemReviewState::Ready)
}

pub(super) fn data_loss(preview: &PlanPreview) -> Option<String> {
    let mut affected = ready(preview)
        .filter(|item| item.operation == PlanOperation::Evict)
        .filter_map(|item| {
            let notice = item.notices.iter().find(|text| text.contains("emptyDir"))?;
            Some(format!("{}: {notice}", object_title(&item.target)))
        });
    let first = affected.next()?;
    let more = affected.count();
    Some(if more == 0 {
        first
    } else {
        format!("{first} Additional affected Pods: {more}.")
    })
}

/// The confirm button says how many objects change. Only ready items are sent.
pub(super) fn confirm_label(preview: &PlanPreview) -> String {
    let count = ready(preview).count();
    if preview.kind == PlanKind::NodeDrain {
        let evicted = ready(preview)
            .filter(|item| item.operation == PlanOperation::Evict)
            .count();
        let pods = plural(evicted, "Pod", "Pods");
        return match (evicted, evicted < count) {
            (0, _) => "Cordon Node".into(),
            (_, true) => format!("Cordon Node and evict {pods}"),
            (_, false) => format!("Evict {pods}"),
        };
    }
    let objects = plural(count, "object", "objects");
    let mut operations = ready(preview).map(|item| item.operation);
    let verb = match operations.next() {
        Some(first) if operations.all(|next| next == first) => operation(first),
        _ if preview.kind == PlanKind::Manifests => "Apply",
        _ => "Change",
    };
    format!("{verb} {objects}")
}

pub(super) fn destructive(preview: &PlanPreview) -> bool {
    ready(preview)
        .any(|item| matches!(item.operation, PlanOperation::Delete | PlanOperation::Evict))
}

fn counts<S: Copy + PartialEq>(
    states: &[S],
    order: &[S],
    label: impl Fn(S) -> (Tone, &'static str),
) -> String {
    order
        .iter()
        .filter_map(|state| {
            let count = states.iter().filter(|own| *own == state).count();
            (count > 0).then(|| format!("{count} {}", label(*state).1.to_lowercase()))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn review_counts(preview: &PlanPreview) -> String {
    let states: Vec<_> = preview.items.iter().map(|item| item.review).collect();
    counts(&states, &REVIEW_ORDER, review_state)
}

/// Some objects are left out although the rest can run.
pub(super) fn leaves_out(preview: &PlanPreview) -> bool {
    preview.review_id.is_some()
        && preview.items.iter().any(|item| {
            matches!(
                item.review,
                PlanItemReviewState::Denied
                    | PlanItemReviewState::Blocked
                    | PlanItemReviewState::Unavailable
            )
        })
}

fn is_gitops(object: &PlanObjectRef) -> bool {
    object
        .api_version
        .split_once('/')
        .is_some_and(|(group, _)| group == "argoproj.io" || group.ends_with(".toolkit.fluxcd.io"))
}

/// What the review says about one object besides its effect, in reading order.
pub(super) fn item_notes(item: &PlanItem) -> Vec<String> {
    let mut notes = Vec::new();
    notes.extend(item.reason.clone());
    if let Some(owner) = &item.managed_by {
        notes.push(if is_gitops(owner) {
            format!(
                "Managed by {}. It can overwrite this change. Change its source to keep it.",
                object_title(owner)
            )
        } else {
            format!("Owner: {}", object_title(owner))
        });
    }
    if let Some(origin) = &item.origin {
        notes.push(match origin.line {
            Some(line) => format!("From {}, line {line}", origin.path),
            None => format!("From {}", origin.path),
        });
    }
    if let Some(reason) = &item.partial_reason {
        notes.push(format!("This preview is not complete. {reason}"));
    }
    notes.extend(item.notices.iter().cloned());
    notes
}

/// Absent when there is nothing to compare. A missing side is empty only for a create or a delete,
/// so a withheld side never reads as an added or removed object.
pub(super) fn item_diff(item: &PlanItem) -> Option<(&str, &str)> {
    match (item.before_yaml.as_deref(), item.after_yaml.as_deref()) {
        (Some(before), Some(after)) => Some((before, after)),
        (None, Some(after))
            if matches!(item.operation, PlanOperation::Create | PlanOperation::Apply) =>
        {
            Some(("", after))
        }
        (Some(before), None) if item.operation == PlanOperation::Delete => Some((before, "")),
        _ => None,
    }
}

pub(super) fn is_active(run: &PlanRun) -> bool {
    matches!(run.state, PlanRunState::Running | PlanRunState::Stopping)
}

/// Whether `next` was read before what `shown` already says, so it must not replace it.
pub(super) fn is_older(next: &PlanRun, shown: &PlanRun) -> bool {
    let progress = |run: &PlanRun| {
        let state = match run.state {
            PlanRunState::Running => 0,
            PlanRunState::Stopping => 1,
            _ => 2,
        };
        let settled = run
            .items
            .iter()
            .filter(|item| {
                !matches!(
                    item.state,
                    PlanItemOutcomeState::Pending | PlanItemOutcomeState::Running
                )
            })
            .count();
        (state, settled)
    };
    let (next_state, next_settled) = progress(next);
    let (state, settled) = progress(shown);
    next_state < state || next_settled < settled
}

/// A noun phrase for the titles of a run that was found again, such as "bulk restart".
pub(super) fn subject(run: &PlanRun) -> String {
    match run.kind {
        PlanKind::Manifests => "manifests".into(),
        PlanKind::NodeDrain => "Node drain".into(),
        PlanKind::GitOpsDefinition => "definition change".into(),
        PlanKind::GitOpsAdministration => "administration change".into(),
        PlanKind::BulkAction => run.items.first().map_or_else(
            || "bulk action".into(),
            |item| format!("bulk {}", operation(item.operation).to_lowercase()),
        ),
    }
}

/// The subject at the start of a title.
pub(super) fn capitalized(subject: &str) -> String {
    let mut letters = subject.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// Without the backend's run nothing is known about objects that had no result yet.
pub(super) fn lost_items(run: &mut PlanRun) {
    for item in &mut run.items {
        if matches!(
            item.state,
            PlanItemOutcomeState::Pending | PlanItemOutcomeState::Running
        ) {
            item.state = PlanItemOutcomeState::Unconfirmed;
            item.message = None;
        }
    }
}

pub(super) fn run_counts(run: &PlanRun) -> String {
    let states: Vec<_> = run.items.iter().map(|item| item.state).collect();
    counts(&states, &OUTCOME_ORDER, outcome_state)
}

/// The items decide what is claimed. "Completed" needs every item to be settled, whatever the state
/// says.
pub(super) fn run_title(run: &PlanRun, lost: bool) -> (Tone, &'static str) {
    let has = |state: PlanItemOutcomeState| run.items.iter().any(|item| item.state == state);
    if lost {
        return (Tone::Warning, "Result not known");
    }
    match run.state {
        PlanRunState::Running => return (Tone::Neutral, "In progress"),
        PlanRunState::Stopping => return (Tone::Warning, "Stopping after the current object"),
        _ => {}
    }
    if has(PlanItemOutcomeState::Unconfirmed) {
        return (Tone::Warning, "Some results are unconfirmed");
    }
    if run.state == PlanRunState::Stopped {
        return (Tone::Warning, "Stopped before the end");
    }
    let settled = run.items.iter().all(|item| {
        matches!(
            item.state,
            PlanItemOutcomeState::Applied
                | PlanItemOutcomeState::Unchanged
                | PlanItemOutcomeState::Excluded
        )
    });
    if run.state == PlanRunState::Completed && settled {
        (Tone::Success, "Completed")
    } else if has(PlanItemOutcomeState::Applied) {
        (Tone::Warning, "Partly applied")
    } else {
        (Tone::Error, "Nothing was applied")
    }
}

/// Whether the backend itself refused the start. Any other error leaves open whether it arrived.
pub(super) fn is_refusal(error: &AppError) -> bool {
    ["Nothing was written.", "Nothing was started."]
        .iter()
        .any(|start| error.message.starts_with(start))
        || matches!(
            error.kind,
            AppErrorKind::ConfirmationRequired
                | AppErrorKind::Validation
                | AppErrorKind::Forbidden
                | AppErrorKind::NotFound
                | AppErrorKind::InvalidResource
                | AppErrorKind::UnsupportedOperation
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn preview(kind: &str, items: &[(&str, &str)]) -> PlanPreview {
        let items: Vec<_> = items
            .iter()
            .enumerate()
            .map(|(index, (operation, review))| {
                json!({
                    "id": index.to_string(), "operation": operation, "review": review,
                    "target": {"apiVersion": "apps/v1", "kind": "Deployment", "namespace": "web", "name": format!("api-{index}")},
                    "effect": "Changes it.", "notices": [],
                })
            })
            .collect();
        serde_json::from_value(json!({
            "reviewId": "review-1", "kind": kind, "clusterContext": "dev", "inputDigest": "abc",
            "onFailure": "stop", "items": items, "notices": [],
        }))
        .unwrap()
    }

    fn run(state: &str, items: &[&str]) -> PlanRun {
        let items: Vec<_> = items
            .iter()
            .enumerate()
            .map(|(index, state)| {
                json!({
                    "id": index.to_string(), "operation": "restart", "state": state,
                    "target": {"apiVersion": "apps/v1", "kind": "Deployment", "name": "api"},
                })
            })
            .collect();
        serde_json::from_value(json!({
            "runId": "run-1", "kind": "bulkAction", "clusterContext": "dev", "inputDigest": "abc",
            "state": state, "items": items, "startedAt": "2026-06-29T10:00:00Z",
        }))
        .unwrap()
    }

    #[test]
    fn the_confirm_button_counts_only_what_is_sent() {
        let label = |kind, items: &[_]| confirm_label(&preview(kind, items));
        assert_eq!(
            label(
                "bulkAction",
                &[
                    ("delete", "ready"),
                    ("delete", "denied"),
                    ("delete", "ready")
                ]
            ),
            "Delete 2 objects"
        );
        assert_eq!(
            label("manifests", &[("create", "ready"), ("apply", "ready")]),
            "Apply 2 objects"
        );
        assert_eq!(
            label(
                "nodeDrain",
                &[
                    ("cordon", "ready"),
                    ("evict", "ready"),
                    ("evict", "excluded")
                ]
            ),
            "Cordon Node and evict 1 Pod"
        );
        assert_eq!(
            label("nodeDrain", &[("cordon", "unchanged"), ("evict", "ready")]),
            "Evict 1 Pod"
        );
    }

    #[test]
    fn a_run_never_claims_more_than_its_items() {
        let title = |state, items: &[_]| run_title(&run(state, items), false).1;
        assert_eq!(
            title("completed", &["applied", "unchanged", "excluded"]),
            "Completed"
        );
        // The state alone is not evidence for the items.
        assert_eq!(title("completed", &["applied", "failed"]), "Partly applied");
        assert_eq!(
            title("partial", &["failed", "notStarted"]),
            "Nothing was applied"
        );
        assert_eq!(
            title("partial", &["applied", "unconfirmed"]),
            "Some results are unconfirmed"
        );
    }

    #[test]
    fn a_lost_run_keeps_known_results_and_opens_the_others() {
        let mut lost = run("running", &["applied", "running", "pending"]);
        lost_items(&mut lost);
        assert_eq!(run_title(&lost, true).1, "Result not known");
        assert_eq!(run_counts(&lost), "1 applied, 2 unconfirmed");
    }

    #[test]
    fn an_older_answer_is_recognized() {
        let shown = run("stopping", &["applied", "running"]);
        assert!(is_older(&run("running", &["applied", "running"]), &shown));
        assert!(is_older(&run("stopping", &["running", "pending"]), &shown));
        assert!(!is_older(&run("stopped", &["applied", "applied"]), &shown));
    }

    #[test]
    fn a_withheld_side_does_not_look_like_a_new_object() {
        let mut item = preview("bulkAction", &[("restart", "ready")])
            .items
            .remove(0);
        item.after_yaml = Some("kind: Deployment".into());
        assert!(item_diff(&item).is_none());
        item.operation = PlanOperation::Create;
        assert_eq!(item_diff(&item), Some(("", "kind: Deployment")));
    }

    #[test]
    fn a_gitops_object_names_its_durable_source() {
        let mut item = preview("bulkAction", &[("restart", "ready")])
            .items
            .remove(0);
        item.managed_by = Some(PlanObjectRef {
            api_version: "argoproj.io/v1alpha1".into(),
            kind: "Application".into(),
            namespace: Some("argocd".into()),
            name: "web".into(),
        });
        assert_eq!(
            item_notes(&item),
            [
                "Managed by Application argocd/web. It can overwrite this change. Change its source to keep it."
            ]
        );
    }

    #[test]
    fn only_an_answer_from_the_backend_is_a_refusal() {
        let error = |message: &str, kind| AppError::new(message, kind);
        assert!(is_refusal(&error(
            "The review expired.",
            AppErrorKind::ConfirmationRequired
        )));
        assert!(!is_refusal(&error(
            "connection closed before message completed",
            AppErrorKind::Network
        )));
        assert!(!is_refusal(&error("cancelled", AppErrorKind::Cancelled)));
    }
}
