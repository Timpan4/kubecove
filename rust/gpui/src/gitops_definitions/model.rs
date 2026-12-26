//! The words of the definition preview, and what of it can be shown. `definition-model.ts` says
//! the same.

use crate::inspector::delivery_trace::object_resource;
use crate::ui::Tone;
use crate::unified_diff::{self, DiffLine, DiffLineKind};
use kubecove_lib::models::{
    DefinitionBasis, DefinitionDifference, DefinitionEffect, DefinitionEvaluator, DefinitionFact,
    DefinitionIssue, DefinitionIssueSeverity, DefinitionPreview, DefinitionRetirementMode,
    DefinitionRetirementOutcome, DefinitionRoute, DefinitionRouteKind, DefinitionTarget,
    DeliveryObjectRef, DeliveryProvider, PlanObjectRef, ResourceSummary,
};
use std::rc::Rc;

const INCOMPLETE: &str = "This list is not complete. Other objects can be affected.";

/// Whether KubeCove can draft this kind.
pub(super) fn is_definition(api_version: &str, kind: &str) -> bool {
    let kinds: &[&str] = match api_version.split('/').next().unwrap_or_default() {
        "argoproj.io" => &["Application", "ApplicationSet", "AppProject"],
        "source.toolkit.fluxcd.io" => &[
            "GitRepository",
            "OCIRepository",
            "HelmRepository",
            "HelmChart",
            "Bucket",
        ],
        "kustomize.toolkit.fluxcd.io" => &["Kustomization"],
        "helm.toolkit.fluxcd.io" => &["HelmRelease"],
        "image.toolkit.fluxcd.io" => &["ImageRepository", "ImagePolicy", "ImageUpdateAutomation"],
        "notification.toolkit.fluxcd.io" => &["Alert", "Provider", "Receiver"],
        _ => &[],
    };
    kinds.contains(&kind)
}

pub(super) fn provider_label(provider: DeliveryProvider) -> &'static str {
    match provider {
        DeliveryProvider::Argo => "Argo CD",
        DeliveryProvider::Flux => "Flux",
    }
}

pub(super) fn mode_label(mode: DefinitionRetirementMode) -> &'static str {
    match mode {
        DefinitionRetirementMode::Cascade => "Remove what it delivered",
        DefinitionRetirementMode::Orphan => "Keep what it delivered",
    }
}

pub(super) fn title(kind: &str, namespace: Option<&str>, name: &str) -> String {
    match namespace {
        Some(namespace) => format!("{kind} {namespace}/{name}"),
        None => format!("{kind} {name}"),
    }
}

pub(super) fn object_title(object: &PlanObjectRef) -> String {
    title(&object.kind, object.namespace.as_deref(), &object.name)
}

/// The object as the details open it. `None` for a kind that has no details here.
pub(super) fn parent_resource(object: &PlanObjectRef, context: &str) -> Option<ResourceSummary> {
    object_resource(&DeliveryObjectRef {
        cluster: context.to_owned(),
        api_version: Some(object.api_version.clone()),
        kind: object.kind.clone(),
        namespace: object.namespace.clone(),
        name: object.name.clone(),
        uid: None,
    })
}

/// Nothing claims the definition. A new definition has no route.
pub(super) fn is_direct(route: Option<&DefinitionRoute>) -> bool {
    route.is_none_or(|route| route.kind == DefinitionRouteKind::Direct)
}

pub(super) fn effect(effect: DefinitionEffect) -> (Tone, &'static str) {
    match effect {
        DefinitionEffect::Added => (Tone::Success, "Added"),
        DefinitionEffect::Changed => (Tone::Neutral, "Changed"),
        DefinitionEffect::Removed => (Tone::Error, "Removed"),
        DefinitionEffect::Preserved => (Tone::Neutral, "Preserved"),
        DefinitionEffect::Unchanged => (Tone::Neutral, "Unchanged"),
        DefinitionEffect::Unknown => (Tone::Warning, "Unknown"),
    }
}

/// Everything after the object name on its line.
pub(super) fn target_detail(target: &DefinitionTarget) -> String {
    let mut detail = match (&target.destination, &target.new_destination) {
        (Some(from), Some(to)) => format!(", {from} → {to}"),
        (Some(from), None) => format!(", {from}"),
        (None, Some(to)) => format!(", → {to}"),
        (None, None) => String::new(),
    };
    for more in [&target.rollout_group, &target.reason]
        .into_iter()
        .flatten()
    {
        detail.push_str(" · ");
        detail.push_str(more);
    }
    detail
}

/// What the basis of a difference is called, and what it can and cannot say.
pub(super) fn basis(basis: DefinitionBasis) -> (&'static str, &'static str) {
    match basis {
        DefinitionBasis::ControllerReported => (
            "Controller report",
            "What the controller last reported. It can be older than the cluster.",
        ),
        DefinitionBasis::LocalRender => (
            "Local render",
            "Rendered by KubeCove. The controller renders it again.",
        ),
        DefinitionBasis::ServerDryRun => (
            "Server dry run",
            "What the API server would store. Nothing was stored.",
        ),
        DefinitionBasis::ObservedLive => ("Live object", "Read from the cluster for this preview."),
    }
}

/// Why the generated objects are not known. Only an Argo CD server the user chose can tell.
fn needs_server(preview: &DefinitionPreview) -> Option<&str> {
    preview
        .generation
        .as_ref()
        .filter(|generation| generation.evaluator == DefinitionEvaluator::NeedsServer)
        .map(|generation| generation.message.as_str())
}

fn targets_known(preview: &DefinitionPreview) -> bool {
    preview.targets_complete && needs_server(preview).is_none()
}

/// Something was left out, so nothing in the preview counts as the whole effect.
pub(super) fn is_partial(preview: &DefinitionPreview) -> bool {
    !preview.partial.is_empty()
        || !targets_known(preview)
        || preview
            .retirement
            .as_ref()
            .is_some_and(|retirement| retirement.outcomes.iter().any(|outcome| !outcome.complete))
}

pub(super) fn is_error(issue: &DefinitionIssue) -> bool {
    issue.severity == DefinitionIssueSeverity::Error
}

/// Why the shown preview cannot go into a review. The backend decides again when it reviews.
pub(super) fn blocked_reason(preview: &DefinitionPreview) -> Option<String> {
    if let Some(reason) = &preview.direct_blocked_reason {
        return Some(reason.clone());
    }
    if preview.issues.iter().any(is_error) {
        return Some("Fix the validation errors first.".into());
    }
    (!targets_known(preview)).then(|| {
        needs_server(preview)
            .unwrap_or("The affected objects are not all known.")
            .into()
    })
}

pub(super) struct Section {
    pub title: &'static str,
    pub warning: bool,
    pub lines: Vec<String>,
    /// Something about the list that is not one of its lines.
    pub note: Option<&'static str>,
}

impl Section {
    fn new(title: &'static str, lines: Vec<String>) -> Self {
        Self {
            title,
            warning: false,
            lines,
            note: None,
        }
    }

    fn warning(title: &'static str, lines: Vec<String>) -> Self {
        Self {
            warning: true,
            ..Self::new(title, lines)
        }
    }
}

fn facts(facts: &[DefinitionFact]) -> Vec<String> {
    facts
        .iter()
        .map(|fact| format!("{}: {}", fact.label, fact.value))
        .collect()
}

/// What the list of affected objects leaves out, with the reason when it is known. An empty list
/// that is not complete is never shown as "nothing is affected". `hint` says how an Argo CD server
/// could name the missing objects.
pub(super) fn target_note(preview: &DefinitionPreview, hint: Option<&str>) -> Option<String> {
    if targets_known(preview) {
        return None;
    }
    let gap = if preview.targets.is_empty() {
        "The affected objects are not known."
    } else {
        "This list is not complete."
    };
    Some(match needs_server(preview) {
        Some(reason) => [Some(gap), Some(reason), hint]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" "),
        None if preview.targets.is_empty() => gap.into(),
        None => INCOMPLETE.into(),
    })
}

/// The sections above the affected objects.
pub(super) fn leading(preview: &DefinitionPreview) -> [Section; 2] {
    let partial = preview.partial.iter().map(|item| item.message.clone());
    let generation = preview.generation.iter().map(|item| item.message.clone());
    [
        Section::warning("Not compared", partial.collect()),
        Section::new("Generated by", generation.collect()),
    ]
}

/// One way of retiring. Both ways always show, next to each other.
pub(super) fn outcome(outcome: &DefinitionRetirementOutcome) -> Section {
    let lines = std::iter::once(outcome.effect.clone())
        .chain(outcome.blocked_reason.clone())
        .chain(
            outcome
                .removed
                .iter()
                .map(|object| format!("Removed: {}", object_title(object))),
        )
        .chain(
            outcome
                .retained
                .iter()
                .map(|object| format!("Kept: {}", object_title(object))),
        )
        .collect();
    Section {
        note: (!outcome.complete).then_some(INCOMPLETE),
        ..Section::new(mode_label(outcome.mode), lines)
    }
}

/// The sections below the affected objects and the two ways of retiring.
pub(super) fn trailing(preview: &DefinitionPreview) -> Vec<Section> {
    let mut sections = Vec::new();
    if let Some(retirement) = &preview.retirement {
        sections.extend([
            Section::new("Finalizers", retirement.finalizers.clone()),
            Section::warning(
                "Recreated by its parent",
                retirement.regeneration.iter().cloned().collect(),
            ),
            Section::new("Retirement settings", facts(&retirement.facts)),
        ]);
    }
    sections.extend([
        Section::new("Steps", preview.steps.clone()),
        Section::new("Compared inputs", facts(&preview.inputs)),
    ]);
    sections
}

#[derive(Clone)]
pub(super) enum Shown {
    Withheld(String),
    Same,
    Patch(Rc<[DiffLine]>),
}

#[derive(Clone)]
pub(super) struct Difference {
    pub title: String,
    pub basis: DefinitionBasis,
    pub shown: Shown,
    /// Some inputs of this object were not compared, so the patch is not the exact one.
    pub incomplete: bool,
}

/// What can be shown of a difference. A withheld reason always wins, and one side alone is only a
/// patch of an object that is added or removed. Otherwise an incomplete render would pass for one.
pub(super) fn difference(
    difference: &DefinitionDifference,
    preview: &DefinitionPreview,
) -> Difference {
    let object = &difference.object;
    let effects = || {
        preview
            .targets
            .iter()
            .filter(|target| target.object == *object)
            .map(|target| target.effect)
    };
    let sides = match (&difference.before_yaml, &difference.after_yaml) {
        _ if difference.withheld_reason.is_some() => Err(difference.withheld_reason.clone()),
        (Some(before), Some(after)) => Ok((before.as_str(), after.as_str())),
        (None, Some(after)) if effects().any(|effect| effect == DefinitionEffect::Added) => {
            Ok(("", after.as_str()))
        }
        (Some(before), None) if effects().any(|effect| effect == DefinitionEffect::Removed) => {
            Ok((before.as_str(), ""))
        }
        (None, None) => Err(Some("No content was reported for this object.".into())),
        _ => Err(Some(
            "Only one side of this object is known, so no patch is shown.".into(),
        )),
    };
    Difference {
        title: object_title(object),
        basis: difference.basis,
        incomplete: preview
            .partial
            .iter()
            .any(|item| item.object.as_ref() == Some(object)),
        shown: match sides {
            Err(reason) => Shown::Withheld(reason.unwrap_or_default()),
            Ok((before, after)) if before == after => Shown::Same,
            // The names in the header are those of an apply. The basis says it here.
            Ok((before, after)) => Shown::Patch(
                unified_diff::compact(before, after)
                    .into_iter()
                    .filter(|line| line.kind != DiffLineKind::Header)
                    .collect(),
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn preview(more: serde_json::Value) -> DefinitionPreview {
        let mut value = json!({
            "provider": "argo", "clusterContext": "mock-dev", "inputDigest": "a", "targetDigest": "b",
            "issues": [], "targets": [], "targetsComplete": true, "differences": [], "inputs": [],
            "partial": [], "steps": [], "files": [],
        });
        for (key, change) in more.as_object().unwrap() {
            value[key] = change.clone();
        }
        serde_json::from_value(value).unwrap()
    }

    fn shown(target: Option<&str>, sides: serde_json::Value) -> Difference {
        let object = json!({
            "apiVersion": "argoproj.io/v1alpha1", "kind": "Application", "namespace": "argocd",
            "name": "shop",
        });
        let mut entry = json!({ "basis": "localRender", "object": object });
        for (key, side) in sides.as_object().unwrap() {
            entry[key] = side.clone();
        }
        let targets: Vec<_> = target
            .iter()
            .map(|effect| json!({ "effect": effect, "relation": "child", "object": object }))
            .collect();
        let preview = preview(json!({ "targets": targets, "differences": [entry] }));
        difference(&preview.differences[0], &preview)
    }

    // Failure mode: a render that is not complete looks like the exact change.

    #[test]
    fn a_withheld_difference_shows_no_part_of_a_patch() {
        let withheld = shown(
            Some("changed"),
            json!({ "beforeYaml": "a: 1\n", "afterYaml": "a: 2\n", "withheldReason": "No key." }),
        );
        assert!(matches!(withheld.shown, Shown::Withheld(reason) if reason == "No key."));
    }

    #[test]
    fn one_side_is_a_patch_only_for_an_added_or_removed_object() {
        let after = json!({ "afterYaml": "a: 2\n" });
        let before = json!({ "beforeYaml": "a: 1\n" });
        assert!(matches!(
            shown(Some("added"), after.clone()).shown,
            Shown::Patch(_)
        ));
        assert!(matches!(
            shown(Some("removed"), before.clone()).shown,
            Shown::Patch(_)
        ));
        for (target, side) in [
            (Some("changed"), after.clone()),
            (Some("unknown"), before),
            (None, after),
            (Some("added"), json!({})),
        ] {
            assert!(matches!(shown(target, side).shown, Shown::Withheld(_)));
        }
    }

    #[test]
    fn a_preview_with_a_gap_is_partial_and_an_unknown_target_set_has_no_review() {
        assert!(!is_partial(&preview(json!({}))));
        let unknown = preview(json!({ "targetsComplete": false }));
        assert!(is_partial(&unknown));
        assert!(blocked_reason(&unknown).is_some());
        assert!(target_note(&unknown, None).is_some());
        let server = preview(json!({ "generation": {
            "evaluator": "needsServer", "message": "The git generator needs a server.",
        } }));
        assert!(is_partial(&server));
        assert_eq!(
            target_note(&server, Some("Connect one.")).as_deref(),
            Some(
                "The affected objects are not known. The git generator needs a server. Connect one."
            )
        );
        assert_eq!(
            blocked_reason(&server).as_deref(),
            Some("The git generator needs a server.")
        );
        let outcome = |complete: bool| {
            json!({ "retirement": {
                "mode": "orphan", "finalizers": [], "facts": [],
                "outcomes": [{
                    "mode": "orphan", "effect": "Keeps it.", "removed": [], "retained": [],
                    "complete": complete,
                }],
            } })
        };
        assert!(is_partial(&preview(outcome(false))));
        assert!(!is_partial(&preview(outcome(true))));
        let warned = |severity: &str| {
            preview(json!({ "issues": [{ "severity": severity, "message": "No." }] }))
        };
        assert!(blocked_reason(&warned("error")).is_some());
        assert!(blocked_reason(&warned("warning")).is_none());
    }
}
