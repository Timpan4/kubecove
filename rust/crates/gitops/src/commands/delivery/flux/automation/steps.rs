//! How far a selected image got: selected, committed, fetched, running.
//!
//! A step is done or not done only when a controller or the live Pods establish it.
use super::pods::{Container, Image, PodRead, parse_image};
use super::{FluxObject, state_facts};
use crate::commands::delivery::evidence;
use crate::models::{
    DeliveryBasis, DeliveryEvidence, FluxImageStep, FluxImageStepKind, FluxImageStepState,
};
use chrono::{DateTime, FixedOffset};
use serde_json::Value;
use std::fmt::Write as _;

/// What a complete, partial or impossible lookup of a related object gave.
pub(super) enum Found<'a> {
    One(&'a FluxObject<'a>),
    /// The lookup was complete and nothing matches. The text says what was searched.
    None(String),
    Unknown,
}

impl<'a> Found<'a> {
    fn object(&self) -> Option<&'a FluxObject<'a>> {
        match self {
            Self::One(object) => Some(object),
            _ => None,
        }
    }
}

pub(super) struct Evidence<'a> {
    pub(super) policy: Found<'a>,
    pub(super) repository: Option<&'a FluxObject<'a>>,
    pub(super) automation: Found<'a>,
    pub(super) source: Option<&'a FluxObject<'a>>,
    pub(super) pods: &'a PodRead,
}

/// An image a policy selected, as Flux records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Selected {
    pub(super) name: String,
    pub(super) tag: String,
    pub(super) digest: Option<String>,
}

fn selected_from(value: &Value) -> Option<Selected> {
    let text = |field: &str| {
        value[field]
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    };
    Some(Selected {
        name: text("name")?,
        tag: text("tag")?,
        digest: text("digest"),
    })
}

/// The policy's selection and the field it is in. `v1beta2` can carry only `latestImage`.
pub(super) fn selection_of(policy: &FluxObject) -> Option<(Selected, &'static str)> {
    if let Some(selected) = policy
        .data
        .pointer("/status/latestRef")
        .and_then(selected_from)
    {
        return Some((selected, "status.latestRef"));
    }
    let selected = selected_in(policy.text("/status/latestImage")?)?;
    Some((selected, "status.latestImage"))
}

/// The selection before the current one and the field it is in.
pub(super) fn previous_of(policy: &FluxObject) -> Option<(Selected, &'static str)> {
    if let Some(previous) = policy
        .data
        .pointer("/status/observedPreviousRef")
        .and_then(selected_from)
    {
        return Some((previous, "status.observedPreviousRef"));
    }
    let previous = selected_in(policy.text("/status/observedPreviousImage")?)?;
    Some((previous, "status.observedPreviousImage"))
}

/// The name and tag in the text form of older `v1beta2` controllers.
fn selected_in(image: &str) -> Option<Selected> {
    let (name, tag) = image.rsplit_once(':')?;
    // A colon before the last slash belongs to the registry's port.
    (!tag.contains('/')).then(|| Selected {
        name: name.to_string(),
        tag: tag.to_string(),
        digest: None,
    })
}

/// A branch, with the field that names it.
pub(super) struct Branch<'a> {
    pub(super) name: &'a str,
    pub(super) evidence: DeliveryEvidence,
}

fn declared_branch<'a>(object: &'a FluxObject<'_>, field: &str) -> Option<Branch<'a>> {
    Some(Branch {
        name: object.text(&format!("/{}", field.replace('.', "/")))?,
        evidence: object.declared(field),
    })
}

/// The branch the source follows, unless another kind of reference takes precedence.
pub(super) fn tracked_branch<'a>(source: &'a FluxObject<'_>) -> Option<Branch<'a>> {
    if ["commit", "name", "semver", "tag"]
        .iter()
        .any(|field| source.text(&format!("/spec/ref/{field}")).is_some())
    {
        return None;
    }
    let field = "spec.ref.branch";
    Some(declared_branch(source, field).unwrap_or_else(|| Branch {
        // source-controller's default.
        name: "master",
        evidence: evidence(DeliveryBasis::Inferred, &source.reference, field),
    }))
}

/// The branch the automation reads: its own checkout, or else what its source follows.
pub(super) fn checkout_branch<'a>(
    automation: &'a FluxObject<'a>,
    source: Option<&'a FluxObject<'a>>,
) -> Option<Branch<'a>> {
    if automation.data.pointer("/spec/git/checkout/ref").is_some() {
        declared_branch(automation, "spec.git.checkout.ref.branch")
    } else {
        source.and_then(tracked_branch)
    }
}

/// The branch the automation pushes to.
pub(super) fn push_branch<'a>(
    automation: &'a FluxObject<'a>,
    source: Option<&'a FluxObject<'a>>,
) -> Option<Branch<'a>> {
    declared_branch(automation, "spec.git.push.branch")
        .or_else(|| checkout_branch(automation, source))
}

/// The commit in a revision such as `main@sha1:<hash>`.
fn commit_of(revision: &str) -> &str {
    revision.rsplit([':', '/']).next().unwrap_or(revision)
}

pub(super) fn short(commit: &str) -> &str {
    commit.get(..12).unwrap_or(commit)
}

/// A suspension or failure the object reports, as a sentence with a leading space.
fn hold(object: &FluxObject) -> String {
    hold_as("It", object)
}

fn hold_as(subject: &str, object: &FluxObject) -> String {
    let facts = state_facts(object);
    if facts.iter().any(|fact| fact.label == "Suspended") {
        return format!(" {subject} is suspended.");
    }
    let failed = |label: &str, value: &str| {
        facts
            .iter()
            .find(|fact| fact.label == label && fact.value == value)
            .and_then(|fact| fact.message.as_deref())
            .map(|message| format!(" {subject} reports {}.", message.trim_end_matches('.')))
    };
    failed("Stalled", "True")
        .or_else(|| failed("Ready", "False"))
        .unwrap_or_default()
}

fn time(text: Option<&str>) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(text?).ok()
}

fn step(
    kind: FluxImageStepKind,
    state: FluxImageStepState,
    message: impl Into<String>,
    evidence: Vec<DeliveryEvidence>,
) -> FluxImageStep {
    FluxImageStep {
        kind,
        state,
        message: message.into(),
        evidence,
    }
}

use FluxImageStepKind::{Commit, Deployment, Fetch, Selection};
use FluxImageStepState::{Done, NotDone, Unknown};

pub(super) fn assess(found: &Evidence<'_>) -> Vec<FluxImageStep> {
    let selection = selection(found);
    // A selection for an older rule can name another repository's image.
    let selected = found
        .policy
        .object()
        .filter(|_| selection.state == Done)
        .and_then(selection_of)
        .map(|(selected, _)| selected);
    let commit = match &selected {
        Some(selected) => commit(found, selected),
        None if selection.state == NotDone => step(
            Commit,
            NotDone,
            "There is no selected tag to commit.",
            Vec::new(),
        ),
        None => step(Commit, Unknown, "The selected tag is unknown.", Vec::new()),
    };
    let fetch = if commit.state == NotDone {
        step(
            Fetch,
            NotDone,
            "There is no pushed commit for this tag to fetch.",
            Vec::new(),
        )
    } else {
        fetch(found)
    };
    let deployment = match &selected {
        Some(selected) => deployment(found.pods, selected),
        None if selection.state == NotDone => step(
            Deployment,
            NotDone,
            "There is no selected tag to run.",
            Vec::new(),
        ),
        None => step(
            Deployment,
            Unknown,
            "The selected tag is unknown.",
            Vec::new(),
        ),
    };
    vec![selection, commit, fetch, deployment]
}

fn selection(found: &Evidence<'_>) -> FluxImageStep {
    let policy = match &found.policy {
        Found::One(policy) => *policy,
        Found::None(searched) => return step(Selection, NotDone, searched, Vec::new()),
        Found::Unknown => {
            return step(
                Selection,
                Unknown,
                "The ImagePolicies could not be read completely.",
                Vec::new(),
            );
        }
    };
    let title = policy.title();
    let Some((selected, field)) = selection_of(policy) else {
        let mut held = hold(policy);
        if let Some(repository) = found.repository {
            held.push_str(&hold_as(&repository.title(), repository));
        }
        return step(
            Selection,
            NotDone,
            format!("{title} has not selected a tag.{held}"),
            vec![policy.reported("status.latestRef")],
        );
    };
    let evidence = vec![policy.reported(field)];
    if !policy.suspended() && !policy.generation_observed() {
        return step(
            Selection,
            Unknown,
            format!(
                "{title} selected {} for an older version of its rule.{}",
                selected.tag,
                hold(policy)
            ),
            evidence,
        );
    }
    step(
        Selection,
        Done,
        format!("{title} selected {}.{}", selected.tag, hold(policy)),
        evidence,
    )
}

/// When the policy reported this selection. Flux moves the transition time when the message
/// changes, and the message names the tag.
fn selected_at(policy: &FluxObject, selected: &Selected) -> Option<String> {
    let ready = policy.ready()?;
    ready
        .message
        .split_whitespace()
        .any(|word| word == selected.tag)
        .then_some(ready.recorded_at)
        .flatten()
        .map(str::to_string)
}

fn commit(found: &Evidence<'_>, selected: &Selected) -> FluxImageStep {
    let automation = match &found.automation {
        Found::One(automation) => *automation,
        Found::None(searched) => {
            return step(
                Commit,
                NotDone,
                format!(
                    "{searched} Flux does not commit {} from here.",
                    selected.tag
                ),
                Vec::new(),
            );
        }
        Found::Unknown => {
            return step(
                Commit,
                Unknown,
                "The ImageUpdateAutomations could not be read completely.",
                Vec::new(),
            );
        }
    };
    let Some(policy) = found.policy.object() else {
        return step(Commit, Unknown, "The policy is unknown.", Vec::new());
    };
    let title = automation.title();
    let tag = &selected.tag;
    let held = hold(automation);
    let field = format!("status.observedPolicies[{}]", policy.reference.name);
    let policies = automation.data.pointer("/status/observedPolicies");
    if policies.is_none()
        && let Some(pushed) = automation.text("/status/lastPushCommit")
    {
        return step(
            Commit,
            Unknown,
            format!(
                "{title} pushed commit {} but does not report which policies it processed, so whether that commit has {tag} is unknown.{held}",
                short(pushed)
            ),
            vec![
                automation.reported("status.observedPolicies"),
                automation.reported("status.lastPushCommit"),
            ],
        );
    }
    let observed = policies
        .and_then(|policies| policies.get(&policy.reference.name))
        .and_then(selected_from);
    if observed.as_ref() != Some(selected) {
        let last = observed.map_or_else(
            || "It has not processed this policy yet.".to_string(),
            |observed| {
                if observed.tag == *tag {
                    format!("It last processed {tag} with another digest.")
                } else {
                    format!("It last processed {}.", observed.tag)
                }
            },
        );
        return step(
            Commit,
            NotDone,
            format!("{title} has not completed a run with {tag}. {last}{held}"),
            vec![automation.reported(&field)],
        );
    }
    let Some(pushed) = automation.text("/status/lastPushCommit") else {
        return step(
            Commit,
            NotDone,
            format!(
                "{title} processed {tag} but has never pushed a commit. Either the files already use the tag, or no update marker names this policy. Flux does not report which.{held}"
            ),
            vec![
                automation.reported(&field),
                automation.reported("status.lastPushCommit"),
            ],
        );
    };
    let pushed_at = automation.text("/status/lastPushTime");
    let selected_at = selected_at(policy, selected);
    let evidence = vec![
        automation.reported(&field),
        DeliveryEvidence {
            recorded_at: pushed_at.map(str::to_string),
            ..automation.reported("status.lastPushCommit")
        },
    ];
    let commit = short(pushed);
    // Both have whole seconds, so a push in the second of the selection can be an earlier one.
    match (time(pushed_at), time(selected_at.as_deref())) {
        (Some(pushed_at), Some(selected_at)) if pushed_at > selected_at => step(
            Commit,
            Done,
            format!(
                "{title} processed {tag} and pushed commit {commit} after it was selected. Flux does not report which files or images the commit changed.{}",
                hold_as("It now", automation)
            ),
            evidence,
        ),
        _ => step(
            Commit,
            Unknown,
            format!(
                "{title} processed {tag}, but its last push, commit {commit}, is not known to be newer than the selection. The files may already use the tag, or no update marker names this policy.{held}"
            ),
            evidence,
        ),
    }
}

fn fetch(found: &Evidence<'_>) -> FluxImageStep {
    let Some(automation) = found.automation.object() else {
        return step(Fetch, Unknown, "The pushed commit is unknown.", Vec::new());
    };
    let Some(pushed) = automation.text("/status/lastPushCommit") else {
        return step(Fetch, Unknown, "The pushed commit is unknown.", Vec::new());
    };
    let Some(source) = found.source else {
        return step(
            Fetch,
            Unknown,
            format!(
                "The source of {} could not be read, so whether it has commit {} is unknown.",
                automation.title(),
                short(pushed)
            ),
            Vec::new(),
        );
    };
    let title = source.title();
    let commit = short(pushed);
    let Some(revision) = source.text("/status/artifact/revision") else {
        return step(
            Fetch,
            NotDone,
            format!(
                "{title} has no artifact, so it has not fetched commit {commit}.{}",
                hold(source)
            ),
            vec![source.reported("status.artifact.revision")],
        );
    };
    let fetched_at = source.text("/status/artifact/lastUpdateTime");
    let evidence = vec![
        automation.reported("status.lastPushCommit"),
        DeliveryEvidence {
            recorded_at: fetched_at.map(str::to_string),
            ..source.reported("status.artifact.revision")
        },
    ];
    if commit_of(revision) == pushed {
        return step(
            Fetch,
            Done,
            format!("The artifact of {title} is commit {commit}."),
            evidence,
        );
    }
    let current = short(commit_of(revision));
    let predates_push = matches!(
        (
            time(fetched_at),
            time(automation.text("/status/lastPushTime")),
        ),
        (Some(fetched), Some(pushed)) if fetched < pushed
    );
    let branches = match (
        push_branch(automation, Some(source)).map(|branch| branch.name),
        tracked_branch(source).map(|branch| branch.name),
    ) {
        (Some(pushed), Some(tracked)) if pushed == tracked => String::new(),
        // Flux pushes the refspec besides the branch, and it can name the tracked branch.
        _ if automation.text("/spec/git/push/refspec").is_some() => {
            " The automation also pushes a refspec, so whether the change needs a merge is unknown."
                .into()
        }
        (Some(pushed), Some(tracked)) => format!(
            " The automation pushes to {pushed} and the source follows {tracked}{}.",
            // A later artifact can already include the merge.
            if predates_push {
                ", so it gets the change only after a merge"
            } else {
                ""
            }
        ),
        _ => " The source does not follow a branch the automation is known to push to.".into(),
    };
    if predates_push {
        return step(
            Fetch,
            NotDone,
            format!(
                "{title} still has commit {current}, fetched before commit {commit} was pushed.{branches}{}",
                hold(source)
            ),
            evidence,
        );
    }
    step(
        Fetch,
        Unknown,
        format!(
            "{title} has commit {current}. Flux does not report whether that includes commit {commit}.{branches}{}",
            hold(source)
        ),
        evidence,
    )
}

#[derive(PartialEq, Eq)]
enum Use {
    Selected,
    /// The spec has the selected image and the container does not run.
    Waiting,
    Other,
    Uncertain,
}

/// Whether `image` names the selection. `None` when a digest without a selected digest
/// cannot be compared with a tag.
fn names(image: &Image, selected: &Selected) -> Option<bool> {
    match (&selected.digest, &image.digest, &image.tag) {
        (Some(wanted), Some(pinned), _) => Some(wanted == pinned),
        (None, Some(_), None) => None,
        (_, _, tag) => Some(tag.as_deref().unwrap_or("latest") == selected.tag),
    }
}

fn usage(container: &Container, selected: &Selected) -> Use {
    let spec = &container.image;
    let Some(desired) = names(spec, selected) else {
        return Use::Uncertain;
    };
    if !container.started {
        return if desired { Use::Waiting } else { Use::Other };
    }
    let reported = container
        .running
        .as_ref()
        .filter(|image| image.name == spec.name);
    let digests = [
        container
            .shown
            .image_id
            .as_deref()
            .and_then(|id| id.rsplit_once('@'))
            .map(|(_, digest)| digest),
        reported.and_then(|image| image.digest.as_deref()),
    ];
    let runs = |digest: &str| digests.contains(&Some(digest));
    let running = if let Some(wanted) = selected.digest.as_deref()
        && digests.iter().any(Option::is_some)
    {
        Some(runs(wanted))
    } else if spec.digest.as_deref().is_some_and(runs) {
        // The runtime names a pinned image by its digest, without the tag.
        Some(desired)
    } else {
        // A tag can move, so it cannot confirm a selected digest that no runtime digest shows.
        reported
            .and_then(|image| names(image, selected))
            .filter(|matches| !matches || selected.digest.is_none())
    };
    // They disagree while the kubelet applies an in-place image update, and when the runtime
    // names the image by another of its tags.
    match (desired, running) {
        (true, Some(true)) => Use::Selected,
        (false, Some(false)) => Use::Other,
        _ => Use::Uncertain,
    }
}

fn deployment(pods: &PodRead, selected: &Selected) -> FluxImageStep {
    let name = parse_image(&selected.name).name;
    let tag = &selected.tag;
    let uses: Vec<Use> = pods
        .containers(&name)
        .map(|container| usage(container, selected))
        .collect();
    let total = uses.len();
    let count = |wanted: Use| uses.iter().filter(|usage| **usage == wanted).count();
    let running = count(Use::Selected);
    let mut message = if total == 0 {
        format!("No running Pod that was read uses {}.", selected.name)
    } else {
        format!("{running} of {total} containers with this image run {tag}.")
    };
    if count(Use::Waiting) > 0 {
        let _ = write!(
            message,
            " {} more have it in their spec but are not running.",
            count(Use::Waiting)
        );
    }
    if count(Use::Uncertain) > 0 {
        let _ = write!(
            message,
            " {} run an image that cannot be matched to the selected digest or tag.",
            count(Use::Uncertain)
        );
    }
    if !pods.complete {
        message.push_str(" Not every Pod was read.");
    }
    let state = if !pods.complete || total == 0 {
        Unknown
    } else if running == total {
        Done
    } else if running == 0 && count(Use::Uncertain) == 0 {
        NotDone
    } else {
        Unknown
    };
    let evidence = pods
        .reported(&name)
        .take(MAX_EVIDENCE_PODS)
        .flat_map(|(object, fields)| {
            fields.into_iter().map(|field| DeliveryEvidence {
                basis: DeliveryBasis::LiveObservation,
                object: object.clone(),
                field: field.into(),
                recorded_at: None,
            })
        })
        .collect();
    step(Deployment, state, message, evidence)
}

const MAX_EVIDENCE_PODS: usize = 5;

pub(super) const fn label(kind: FluxImageStepKind) -> &'static str {
    match kind {
        Selection => "Selection",
        Commit => "Commit",
        Fetch => "Fetch",
        Deployment => "Deployment",
    }
}

/// The first step known not to have happened, and the path in one or two sentences.
pub(super) fn conclude(steps: &[FluxImageStep]) -> (Option<FluxImageStepKind>, String) {
    let missing = steps.iter().position(|step| step.state == NotDone);
    let unknown: Vec<&str> = steps[..missing.unwrap_or(steps.len())]
        .iter()
        .filter(|step| step.state == Unknown)
        .map(|step| label(step.kind))
        .collect();
    let mut summary = match missing {
        Some(index) => format!(
            "{} is the first step that has not happened.",
            label(steps[index].kind)
        ),
        None if unknown.is_empty() => {
            "The selected tag is running. A commit pushed after its selection was fetched, but Flux does not report what it changed.".to_string()
        }
        None => "No step is known to be missing.".to_string(),
    };
    if !unknown.is_empty() {
        let _ = write!(summary, " Unknown: {}.", unknown.join(", "));
    }
    (missing.map(|index| steps[index].kind), summary)
}
