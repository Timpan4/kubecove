//! What a Helm review and run say. Both clients show the same words, and the shared scenarios
//! compare these lines.

use crate::ui::Tone;
use kubecove_lib::models::{
    AppError, HelmCrdState, HelmHookEvent, HelmOperationKind, HelmOperationPreview,
    HelmOperationRun, HelmOperationTarget, HelmRecordOutcome, HelmReleaseCondition,
    HelmSchemaState, HelmTemplateLookup, HelmValueChange, HelmValueChangeKind, PlanItem,
    PlanItemOutcomeState, PlanItemReviewState, PlanObjectRef, PlanOperation, PlanRunState,
};

/// A list up to this long shows every object in the order Helm changes them. A longer one starts
/// with the changes and folds the unchanged objects.
const WHOLE_LIST: usize = 8;

pub(super) fn action(kind: HelmOperationKind) -> &'static str {
    match kind {
        HelmOperationKind::Install => "Install chart",
        HelmOperationKind::Upgrade => "Upgrade",
        HelmOperationKind::Rollback => "Roll back",
        HelmOperationKind::Uninstall => "Uninstall",
    }
}

pub(super) fn noun(kind: HelmOperationKind) -> &'static str {
    match kind {
        HelmOperationKind::Install => "install",
        HelmOperationKind::Upgrade => "upgrade",
        HelmOperationKind::Rollback => "rollback",
        HelmOperationKind::Uninstall => "uninstall",
    }
}

pub(super) fn confirm_label(kind: HelmOperationKind) -> &'static str {
    match kind {
        HelmOperationKind::Install => "Install release",
        HelmOperationKind::Upgrade => "Upgrade release",
        HelmOperationKind::Rollback => "Roll back release",
        HelmOperationKind::Uninstall => "Uninstall release",
    }
}

pub(super) fn release_name(target: &HelmOperationTarget) -> String {
    format!("{}/{}", target.namespace, target.name)
}

pub(super) fn condition(status: HelmReleaseCondition) -> &'static str {
    match status {
        HelmReleaseCondition::NotInstalled => "Not installed",
        HelmReleaseCondition::Deployed => "Deployed",
        HelmReleaseCondition::Failed => "Failed",
        HelmReleaseCondition::PendingInstall => "Pending install",
        HelmReleaseCondition::PendingUpgrade => "Pending upgrade",
        HelmReleaseCondition::PendingRollback => "Pending rollback",
        HelmReleaseCondition::Uninstalling => "Uninstalling",
        HelmReleaseCondition::Uninstalled => "Uninstalled",
        HelmReleaseCondition::Superseded => "Superseded",
        HelmReleaseCondition::Unknown => "Unknown status",
    }
}

pub(super) fn object_title(object: &PlanObjectRef) -> String {
    match object.namespace.as_deref().filter(|name| !name.is_empty()) {
        Some(namespace) => format!("{} {namespace}/{}", object.kind, object.name),
        None => format!("{} {}", object.kind, object.name),
    }
}

/// What the operation does to one object. A state other than ready says why nothing is sent.
pub(super) fn item_state(item: &PlanItem) -> (Tone, &'static str) {
    match item.review {
        PlanItemReviewState::Ready => match item.operation {
            PlanOperation::Create => (Tone::Success, "Create"),
            PlanOperation::Delete => (Tone::Error, "Delete"),
            _ => (Tone::Warning, "Update"),
        },
        PlanItemReviewState::Unchanged => (Tone::Neutral, "No change"),
        PlanItemReviewState::Excluded => (Tone::Neutral, "Kept"),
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
        PlanItemOutcomeState::Excluded => (Tone::Neutral, "Kept"),
        PlanItemOutcomeState::Failed => (Tone::Error, "Failed"),
        PlanItemOutcomeState::Unconfirmed => (Tone::Warning, "Unconfirmed"),
        PlanItemOutcomeState::NotStarted => (Tone::Neutral, "Not started"),
    }
}

pub(super) fn crd_state(state: HelmCrdState) -> (Tone, &'static str) {
    match state {
        HelmCrdState::Create => (Tone::Success, "Create"),
        HelmCrdState::Kept => (Tone::Neutral, "Kept"),
        HelmCrdState::Differs => (Tone::Warning, "Kept, the chart has another version"),
        HelmCrdState::Missing => (Tone::Warning, "Missing, not created"),
        HelmCrdState::Unavailable => (Tone::Warning, "Not checked"),
    }
}

/// The value and its change. A hidden value never shows either side.
pub(super) fn value_line(change: &HelmValueChange) -> String {
    let path = &change.path;
    let kind = match change.change {
        HelmValueChangeKind::Added => "Added",
        HelmValueChangeKind::Changed => "Changed",
        HelmValueChangeKind::Removed => "Removed",
    };
    let text = if change.redacted {
        format!("{kind}, value hidden")
    } else {
        match (change.change, &change.before, &change.after) {
            (HelmValueChangeKind::Added, _, Some(after)) => format!("Added, {after}"),
            (HelmValueChangeKind::Removed, Some(before), _) => format!("Removed, was {before}"),
            (HelmValueChangeKind::Changed, Some(before), Some(after)) => {
                format!("{before} \u{2192} {after}")
            }
            _ => kind.to_owned(),
        }
    };
    format!("{path}: {text}")
}

pub(super) fn chart_lines(preview: &HelmOperationPreview) -> Vec<String> {
    let mut lines = Vec::new();
    let (before, after) = (&preview.chart_before, &preview.chart_after);
    match (before, after) {
        (Some(before), Some(after)) if before.name != after.name => lines.push(format!(
            "Version: {} {} \u{2192} {} {}",
            before.name, before.version, after.name, after.version
        )),
        (Some(before), Some(after)) if before.version != after.version => lines.push(format!(
            "Version: {} \u{2192} {}",
            before.version, after.version
        )),
        (Some(_), Some(chart)) => lines.push(format!("Version: {}, no change", chart.version)),
        (None, Some(chart)) | (Some(chart), None) => {
            lines.push(format!("Version: {}", chart.version));
        }
        (None, None) => {}
    }
    if let Some(digest) = &preview.chart_digest {
        lines.push(format!("Digest: sha256:{digest}"));
    }
    let schema = match preview.schema {
        HelmSchemaState::Passed => Some("Values match the chart's schema".to_owned()),
        HelmSchemaState::Failed => Some(
            preview
                .schema_message
                .clone()
                .unwrap_or_else(|| "Values do not match the chart's schema".into()),
        ),
        HelmSchemaState::Absent => {
            Some("The chart has none, so the values were not checked".to_owned())
        }
        HelmSchemaState::NotApplicable => None,
    };
    lines.extend(schema.map(|schema| format!("Schema: {schema}")));
    lines
}

fn hook_event(event: HelmHookEvent) -> &'static str {
    match event {
        HelmHookEvent::PreInstall => "Pre-install",
        HelmHookEvent::PostInstall => "Post-install",
        HelmHookEvent::PreUpgrade => "Pre-upgrade",
        HelmHookEvent::PostUpgrade => "Post-upgrade",
        HelmHookEvent::PreRollback => "Pre-rollback",
        HelmHookEvent::PostRollback => "Post-rollback",
        HelmHookEvent::PreDelete => "Pre-delete",
        HelmHookEvent::PostDelete => "Post-delete",
    }
}

pub(super) fn hook_line(event: HelmHookEvent, target: &PlanObjectRef) -> String {
    format!("{}: {}", hook_event(event), object_title(target))
}

pub(super) fn lookup_line(lookup: &HelmTemplateLookup) -> String {
    let namespace = lookup.namespace.as_deref().filter(|name| !name.is_empty());
    let object = match (namespace, lookup.name.as_deref()) {
        (Some(namespace), Some(name)) => format!("{} {namespace}/{name}", lookup.kind),
        (None, Some(name)) => format!("{} {name}", lookup.kind),
        (Some(namespace), None) => format!("All {} objects in {namespace}", lookup.kind),
        (None, None) => format!("All {} objects", lookup.kind),
    };
    let found = if lookup.found { "Found" } else { "Not found" };
    format!("{object}: {found}")
}

/// The recorded status, which counts only when its own write was accepted.
pub(super) fn record_line(record: &HelmRecordOutcome) -> String {
    let what = match record.revision {
        Some(revision) => format!("Revision {revision}"),
        None => "Release".into(),
    };
    let status = if settled(record.state) {
        condition(record.status)
    } else {
        outcome_state(record.state).1
    };
    format!("{what}: {status}")
}

/// How many objects get which change, in the words of the rows.
pub(super) fn counts(states: impl Iterator<Item = &'static str>) -> String {
    let mut counted: Vec<(&str, usize)> = Vec::new();
    for state in states {
        match counted.iter_mut().find(|(own, _)| *own == state) {
            Some((_, count)) => *count += 1,
            None => counted.push((state, 1)),
        }
    }
    counted
        .into_iter()
        .map(|(state, count)| format!("{count} {}", state.to_lowercase()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The rows to show, each with its place in the run, and how many unchanged objects can fold.
/// Nothing folds in a short list, so it keeps the order of the run.
pub(super) fn rows<T>(
    items: &[T],
    open: bool,
    unchanged: impl Fn(&T) -> bool,
) -> (Vec<(usize, &T)>, usize) {
    let folded = items.iter().filter(|item| unchanged(item)).count();
    if items.len() <= WHOLE_LIST || folded == 0 {
        return (items.iter().enumerate().collect(), 0);
    }
    let (mut quiet, mut shown) = (Vec::new(), Vec::new());
    for row in items.iter().enumerate() {
        if unchanged(row.1) {
            quiet.push(row);
        } else {
            shown.push(row);
        }
    }
    if open {
        shown.extend(quiet);
    }
    (shown, folded)
}

pub(super) fn folded_label(count: usize, open: bool) -> String {
    let verb = if open { "Hide" } else { "Show" };
    match count {
        1 => format!("{verb} 1 unchanged object"),
        _ => format!("{verb} {count} unchanged objects"),
    }
}

/// What the review says about one object besides its effect, in reading order.
pub(super) fn item_notes(item: &PlanItem) -> Vec<String> {
    let mut notes: Vec<String> = item.reason.iter().cloned().collect();
    if let Some(owner) = &item.managed_by {
        notes.push(format!("Managed by {}", object_title(owner)));
    }
    if let Some(reason) = &item.partial_reason {
        notes.push(format!("This preview is not complete. {reason}"));
    }
    notes.extend(item.notices.iter().cloned());
    // Both sides are redacted, so a change of a hidden value leaves them equal.
    if item.review == PlanItemReviewState::Ready
        && item.before_yaml.is_some()
        && item.before_yaml == item.after_yaml
    {
        notes.push("Only hidden values change.".into());
    }
    notes
}

/// Absent when there is nothing to compare. A missing side is empty only for a create or a delete,
/// so a withheld side never reads as an added or removed object.
pub(super) fn item_diff(item: &PlanItem) -> Option<(&str, &str)> {
    if item.review != PlanItemReviewState::Ready {
        return None;
    }
    match (item.before_yaml.as_deref(), item.after_yaml.as_deref()) {
        (Some(before), Some(after)) if before != after => Some((before, after)),
        (None, Some(after)) if item.operation == PlanOperation::Create => Some(("", after)),
        (Some(before), None) if item.operation == PlanOperation::Delete => Some((before, "")),
        _ => None,
    }
}

fn outcomes(run: &HelmOperationRun) -> impl Iterator<Item = PlanItemOutcomeState> {
    let items = run.items.iter().map(|item| item.state);
    let hooks = run.hooks.iter().map(|hook| hook.state);
    let crds = run.crds.iter().map(|crd| crd.state);
    items.chain(hooks).chain(crds).chain([run.record.state])
}

pub(super) fn has(run: &HelmOperationRun, state: PlanItemOutcomeState) -> bool {
    outcomes(run).any(|own| own == state)
}

pub(super) fn is_active(run: &HelmOperationRun) -> bool {
    matches!(run.state, PlanRunState::Running | PlanRunState::Stopping)
}

pub(super) fn settled(state: PlanItemOutcomeState) -> bool {
    matches!(
        state,
        PlanItemOutcomeState::Applied
            | PlanItemOutcomeState::Unchanged
            | PlanItemOutcomeState::Excluded
    )
}

/// Every write has to be settled before anything reads as completed, whatever the state says.
pub(super) fn run_title(run: &HelmOperationRun, lost: bool) -> (Tone, &'static str) {
    if lost {
        return (Tone::Warning, "Result not known");
    }
    match run.state {
        PlanRunState::Running => (Tone::Neutral, "Running"),
        PlanRunState::Stopping => (Tone::Warning, "Stopping"),
        PlanRunState::Stopped => (Tone::Warning, "Stopped"),
        PlanRunState::Partial => (Tone::Warning, "Partly done"),
        PlanRunState::Completed => {
            if outcomes(run).all(settled) {
                (Tone::Success, "Completed")
            } else {
                (Tone::Warning, "Partly done")
            }
        }
    }
}

/// The backend's message, unless it claims more than the steps show.
pub(super) fn run_message(run: &HelmOperationRun) -> String {
    if run.state == PlanRunState::Completed && !outcomes(run).all(settled) {
        return "Not every step has a confirmed result. Check the steps below.".into();
    }
    run.message.clone()
}

/// Whether `next` was read before what `shown` already says, so it must not replace it.
pub(super) fn is_older(next: &HelmOperationRun, shown: &HelmOperationRun) -> bool {
    let progress = |run: &HelmOperationRun| {
        let state = match run.state {
            PlanRunState::Running => 0,
            PlanRunState::Stopping => 1,
            _ => 2,
        };
        (
            state,
            outcomes(run).filter(|state| !is_open(*state)).count(),
        )
    };
    let (next_state, next_settled) = progress(next);
    let (state, settled) = progress(shown);
    next_state < state || (next_state == state && next_settled < settled)
}

fn is_open(state: PlanItemOutcomeState) -> bool {
    matches!(
        state,
        PlanItemOutcomeState::Pending | PlanItemOutcomeState::Running
    )
}

/// Without the backend's run nothing is known about a write that had no result yet.
pub(super) fn lose(run: &mut HelmOperationRun) {
    let items = run.items.iter_mut().map(|item| &mut item.state);
    let hooks = run.hooks.iter_mut().map(|hook| &mut hook.state);
    let crds = run.crds.iter_mut().map(|crd| &mut crd.state);
    for state in items
        .chain(hooks)
        .chain(crds)
        .chain([&mut run.record.state])
    {
        if is_open(*state) {
            *state = PlanItemOutcomeState::Unconfirmed;
        }
    }
}

/// Whether the backend itself refused the start. Any other error leaves open whether it arrived.
/// The prefix is the contract, because an error kind alone does not tell what was written.
pub(super) fn is_refusal(error: &AppError) -> bool {
    error.message.starts_with("Nothing was written.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(state: &str, items: &[&str], hook: &str, record: &str) -> HelmOperationRun {
        let target =
            json!({"apiVersion": "v1", "kind": "Service", "namespace": "web", "name": "a"});
        let items: Vec<_> = items
            .iter()
            .enumerate()
            .map(|(id, state)| {
                json!({"id": id.to_string(), "operation": "apply", "target": target, "state": state})
            })
            .collect();
        serde_json::from_value(json!({
            "runId": "run", "operation": "upgrade", "state": state, "message": "",
            "target": {"clusterContext": "dev", "namespace": "web", "name": "api"},
            "record": {"revision": 2, "status": "deployed", "state": record},
            "items": items, "crds": [], "startedAt": "2026-06-29T10:00:00Z",
            "hooks": [{"id": "h", "event": "preUpgrade", "target": target, "state": hook}],
        }))
        .unwrap()
    }

    #[test]
    fn completed_needs_every_write_to_be_settled() {
        let title = |run: &HelmOperationRun| run_title(run, false).1;
        let done = ["applied", "unchanged", "excluded"];
        assert_eq!(
            title(&run("completed", &done, "applied", "applied")),
            "Completed"
        );
        for unsettled in ["failed", "unconfirmed", "notStarted", "pending", "running"] {
            for run in [
                run("completed", &["applied", unsettled], "applied", "applied"),
                run("completed", &done, unsettled, "applied"),
                run("completed", &done, "applied", unsettled),
            ] {
                assert_eq!(title(&run), "Partly done", "{unsettled}");
            }
        }
    }

    #[test]
    fn a_lost_run_keeps_known_results_and_opens_the_others() {
        let mut lost = run("running", &["applied", "running"], "applied", "pending");
        lose(&mut lost);
        assert_eq!(run_title(&lost, true).1, "Result not known");
        assert_eq!(lost.items[0].state, PlanItemOutcomeState::Applied);
        assert_eq!(lost.items[1].state, PlanItemOutcomeState::Unconfirmed);
        assert_eq!(record_line(&lost.record), "Revision 2: Unconfirmed");
    }

    #[test]
    fn an_older_answer_does_not_replace_a_newer_one() {
        let early = run("running", &["running", "pending"], "applied", "pending");
        let later = run("running", &["applied", "running"], "applied", "pending");
        let stopped = run("stopped", &["applied", "notStarted"], "applied", "applied");
        assert!(is_older(&early, &later));
        assert!(is_older(&later, &stopped));
        assert!(!is_older(&later, &early));
        assert!(!is_older(&stopped, &later));
    }

    #[test]
    fn a_long_list_starts_with_the_changes_and_keeps_their_place() {
        let items: Vec<usize> = (0..=WHOLE_LIST).collect();
        let unchanged = |item: &usize| !item.is_multiple_of(4);
        let places = |rows: Vec<(usize, &usize)>| -> Vec<usize> {
            rows.into_iter().map(|(place, _)| place).collect()
        };
        let (closed, folded) = rows(&items, false, unchanged);
        assert_eq!((places(closed), folded), (vec![0, 4, 8], 6));
        let (open, folded) = rows(&items, true, unchanged);
        assert_eq!((open.len(), folded), (items.len(), 6));
        assert_eq!(places(open)[..4], [0, 4, 8, 1]);
        let (short, folded) = rows(&items[..WHOLE_LIST], false, unchanged);
        assert_eq!((short.len(), folded), (WHOLE_LIST, 0));
    }
}
