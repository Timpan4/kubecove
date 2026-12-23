//! What the Delivery section says, as `delivery-trace.ts` says it, each fact with its exact object
//! and field.

mod lineage;

use super::objects::{is_gitops, label, object_label, object_resource, same_object};
use crate::preferences::TimestampTimezone;
use kubecove_lib::models::{
    DeliveryBasis, DeliveryBlocker, DeliveryBlockerKind, DeliveryClaim, DeliveryClaimConfirmation,
    DeliveryContainer, DeliveryController, DeliveryDestinationState, DeliveryEvidence,
    DeliveryGapReason, DeliveryObjectRef, DeliveryProvider, DeliveryRevisionRole, DeliveryRollout,
    DeliveryState, DeliveryTrace, DeliveryWorkload, ResourceSummary,
};

const MANAGED_WORKLOAD_LIMIT: usize = 10;
const EVIDENCE_POD_LIMIT: usize = 3;

/// A timestamp that always names its zone, because a hold's end is read by people in several.
pub(in crate::inspector) fn zoned_timestamp(value: &str, timezone: TimestampTimezone) -> String {
    let Ok(parsed) = chrono::DateTime::parse_from_rfc3339(value) else {
        return value.to_owned();
    };
    match timezone {
        TimestampTimezone::Local => parsed
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M UTC%:z")
            .to_string(),
        TimestampTimezone::Utc => parsed
            .with_timezone(&chrono::Utc)
            .format("%Y-%m-%d %H:%M UTC")
            .to_string(),
    }
}

pub(super) fn state_label(state: DeliveryState) -> &'static str {
    match state {
        DeliveryState::Delivered => "Delivered",
        DeliveryState::Held => "Held",
        DeliveryState::Blocked => "Blocked",
        DeliveryState::Failed => "Failed",
        DeliveryState::Progressing => "Progressing",
        DeliveryState::Unverified => "Unverified",
    }
}

fn basis_label(basis: DeliveryBasis) -> &'static str {
    match basis {
        DeliveryBasis::ControllerReport => "Controller report",
        DeliveryBasis::LiveObservation => "Live observation",
        DeliveryBasis::Declared => "Declared",
        DeliveryBasis::Inferred => "Inferred by KubeCove",
    }
}

fn evidence_line(evidence: &DeliveryEvidence, timezone: TimestampTimezone) -> String {
    let mut line = format!(
        "{} · {} · {}",
        basis_label(evidence.basis),
        object_label(&evidence.object),
        evidence.field
    );
    if let Some(recorded) = &evidence.recorded_at {
        line.push_str(&format!(
            " · recorded {}",
            zoned_timestamp(recorded, timezone)
        ));
    }
    line
}

/// Whether a blocker stops nothing known. A failed rollout is live evidence, so it always counts.
fn is_idle(blocker: &DeliveryBlocker, controller: &DeliveryController) -> bool {
    blocker.kind != DeliveryBlockerKind::Rollout
        && matches!(
            controller.state,
            DeliveryState::Unverified | DeliveryState::Delivered
        )
}

fn blocker_title(blocker: &DeliveryBlocker, idle: bool) -> String {
    let title = match blocker.kind {
        DeliveryBlockerKind::SyncWindow => "Sync window",
        DeliveryBlockerKind::ManualSync => "Manual sync",
        DeliveryBlockerKind::Suspended => "Suspended",
        DeliveryBlockerKind::Dependency if idle => "Dependency",
        DeliveryBlockerKind::Source if idle => "Source",
        DeliveryBlockerKind::Dependency => "Blocked by a dependency",
        DeliveryBlockerKind::Source => "Blocked by a source",
        DeliveryBlockerKind::Reconcile => "Controller failed",
        DeliveryBlockerKind::Rollout => "Rollout failed",
    };
    if blocker.intentional && !idle {
        format!("Held on purpose · {}", title.to_lowercase())
    } else {
        title.to_owned()
    }
}

pub(super) struct BlockerView {
    pub title: String,
    /// A hold someone configured, or a blocker that stops nothing known. Not shown as an error.
    pub neutral: bool,
    pub message: String,
    /// What the title cannot say: whose blocker it is, or that no change is known to wait.
    pub note: Option<String>,
    pub next_eligible: Option<String>,
    pub evidence: Vec<String>,
    pub inspect: Inspect,
}

/// The next object to inspect.
pub(super) enum Inspect {
    /// It is the one already open.
    Here,
    Open(Open),
    /// It has no page, or lives in an unverified cluster.
    Named(String),
}

/// A button that opens the object it names.
#[derive(Clone)]
pub(super) struct Open {
    pub label: String,
    pub resource: ResourceSummary,
}

/// The full text behind a short form, for the copy button beside it.
pub(super) struct FullText {
    pub label: &'static str,
    pub value: String,
}

impl FullText {
    /// `None` when the short form left nothing out.
    fn of(label: &'static str, value: &str) -> Option<Self> {
        (short_hashes(value) != value).then(|| Self {
            label,
            value: value.to_owned(),
        })
    }
}

/// Commit hashes and digests cut to a length that still tells them apart. Only a whole word is one,
/// so a name that only contains hex digits stays as it is. A full stop can end it.
pub(super) fn short_hashes(text: &str) -> String {
    let in_word =
        |character: char| character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '-');
    let mut short = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(in_word) {
        let (before, tail) = rest.split_at(start);
        let end = tail
            .find(|character| !in_word(character))
            .unwrap_or(tail.len());
        let (word, after) = tail.split_at(end);
        short.push_str(before);
        let hash = word.trim_end_matches('.');
        let kept = match hash.len() {
            40 => 8,
            64 | 128 => 12,
            _ => hash.len(),
        };
        if hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            short.push_str(&hash[..kept]);
            short.push_str(&word[hash.len()..]);
        } else {
            short.push_str(word);
        }
        rest = after;
    }
    short.push_str(rest);
    short
}

#[derive(Default)]
pub(super) struct Fact {
    pub label: String,
    pub value: String,
    pub note: Option<String>,
    /// Set when `value` or `note` is a short form.
    pub copy_value: Option<FullText>,
    pub copy_note: Option<FullText>,
    pub evidence: Vec<String>,
    pub open: Option<Open>,
}

#[derive(Default)]
pub(super) struct Section {
    pub title: String,
    pub badge: Option<Badge>,
    pub open: Option<Open>,
    pub note: Option<&'static str>,
    pub facts: Vec<Fact>,
}

/// A controller that finished says so in its own words while the trace as a whole did not deliver.
#[derive(Clone, Copy)]
pub(super) enum Badge {
    State(DeliveryState),
    ReportsDelivered,
}

/// The trace's sentence, without the cause at its end, which the blocker's own card states.
pub(super) fn summary(trace: &DeliveryTrace) -> String {
    trace
        .controllers
        .iter()
        .flat_map(|controller| &controller.blockers)
        .find_map(|blocker| {
            let cause = blocker.message.trim_end_matches('.');
            trace.summary.strip_suffix(&format!(" {cause}."))
        })
        .unwrap_or(&trace.summary)
        .to_owned()
}

/// Everything the section shows below the summary.
pub(super) struct View {
    pub blockers: Vec<BlockerView>,
    /// Competing claims come first, because a conflict explains the state.
    pub sections: Vec<Section>,
    pub gaps: Vec<(&'static str, String)>,
    pub read_at: String,
}

fn provider(provider: DeliveryProvider) -> &'static str {
    match provider {
        DeliveryProvider::Argo => "Argo CD",
        DeliveryProvider::Flux => "Flux",
    }
}

struct Builder<'a> {
    trace: &'a DeliveryTrace,
    timezone: TimestampTimezone,
}

impl Builder<'_> {
    /// An unverified destination's objects live in a cluster KubeCove cannot name, so a
    /// same-named object in this context would be the wrong one.
    fn resource(
        &self,
        object: &DeliveryObjectRef,
        controller: Option<&DeliveryController>,
    ) -> Option<ResourceSummary> {
        let elsewhere = controller.is_some_and(|controller| {
            controller.destination.state == DeliveryDestinationState::Unverified
        });
        if same_object(object, &self.trace.target) || (elsewhere && !is_gitops(object)) {
            return None;
        }
        object_resource(object)
    }

    fn open(
        &self,
        object: &DeliveryObjectRef,
        controller: Option<&DeliveryController>,
    ) -> Option<Open> {
        self.resource(object, controller).map(|resource| Open {
            label: format!("Open {}", object_label(object)),
            resource,
        })
    }

    fn claim(&self, label_text: &str, claim: &DeliveryClaim) -> Fact {
        Fact {
            label: label_text.to_owned(),
            value: label(&claim.kind, claim.namespace.as_deref(), &claim.name),
            note: Some(
                match claim.confirmation {
                    DeliveryClaimConfirmation::Confirmed => "The controller lists this object.",
                    DeliveryClaimConfirmation::NotReported => {
                        "The controller does not list this object."
                    }
                    DeliveryClaimConfirmation::Unknown => {
                        "The controller's report could not be checked."
                    }
                }
                .to_owned(),
            ),
            evidence: vec![evidence_line(&claim.evidence, self.timezone)],
            ..Default::default()
        }
    }

    /// The controller behind one of several claims. A single claim's controller opens from its own section.
    fn claimant(&self, claim: &DeliveryClaim) -> Option<&DeliveryController> {
        let mut controllers = self.trace.controllers.iter();
        controllers.find(|controller| {
            let object = &controller.object;
            self.trace.claims_conflict
                && object.kind == claim.kind
                && object.name == claim.name
                && object.namespace == claim.namespace
        })
    }

    fn controller(&self, controller: &DeliveryController) -> Section {
        let several = controller.sources.len() > 1;
        let line = |evidence| vec![evidence_line(evidence, self.timezone)];
        let mut facts: Vec<Fact> = controller
            .revisions
            .iter()
            .map(|revision| {
                let role = match revision.role {
                    DeliveryRevisionRole::Configured => "Configured",
                    DeliveryRevisionRole::Available => "Available",
                    DeliveryRevisionRole::Attempted => "Attempted",
                    DeliveryRevisionRole::Applied => "Applied",
                };
                Fact {
                    label: match revision.source_index {
                        Some(index) if several => format!("{role}, source {}", index + 1),
                        _ => role.to_owned(),
                    },
                    value: short_hashes(&revision.value),
                    copy_value: FullText::of("revision", &revision.value),
                    evidence: line(&revision.evidence),
                    ..Default::default()
                }
            })
            .collect();
        let destination = &controller.destination;
        facts.push(Fact {
            label: "Destination".into(),
            value: match &destination.namespace {
                Some(namespace) => format!("{}, namespace {namespace}", destination.label),
                None => destination.label.clone(),
            },
            note: match (destination.state, controller.provider) {
                (DeliveryDestinationState::Unverified, _) => Some(
                    "Unverified. No context is known to be this cluster, so its live objects are not read or opened.",
                ),
                (DeliveryDestinationState::SameCluster, DeliveryProvider::Argo) => {
                    Some("The cluster this controller runs in.")
                }
                (DeliveryDestinationState::SameCluster, DeliveryProvider::Flux) => None,
            }
            .map(str::to_owned),
            evidence: line(&destination.evidence),
            ..Default::default()
        });
        facts.extend(
            controller
                .sources
                .iter()
                .enumerate()
                .map(|(index, source)| {
                    let object = source.object.as_ref();
                    let (note, read) = self.source_role(controller, index);
                    Fact {
                        label: if several {
                            format!("Source {}", index + 1)
                        } else {
                            "Source".into()
                        },
                        value: match &source.path {
                            Some(path) => format!("{}, path {path}", source.label),
                            None => source.label.clone(),
                        },
                        note,
                        evidence: std::iter::once(format!(
                            "{} · {}",
                            basis_label(DeliveryBasis::Declared),
                            object_label(object.unwrap_or(&controller.object))
                        ))
                        .chain(read)
                        .collect(),
                        open: object.and_then(|object| self.open(object, None)),
                        ..Default::default()
                    }
                }),
        );
        facts.extend(controller.statuses.iter().map(|status| {
            Fact {
                label: lineage::status_label(status).to_owned(),
                value: status.value.clone(),
                note: status.message.as_deref().map(short_hashes),
                copy_note: status
                    .message
                    .as_deref()
                    .and_then(|message| FullText::of("message", message)),
                evidence: line(&status.evidence),
                ..Default::default()
            }
        }));
        facts
            .extend(lineage::other_claims(controller).map(|claim| self.claim("Managed by", claim)));
        let reported = basis_label(DeliveryBasis::ControllerReport);
        let workloads = &controller.managed_workloads;
        facts.extend(
            workloads
                .iter()
                .take(MANAGED_WORKLOAD_LIMIT)
                .map(|workload| Fact {
                    label: "Manages".into(),
                    value: object_label(workload),
                    note: None,
                    evidence: vec![format!("{reported} · by name")],
                    open: self.open(workload, Some(controller)),
                    ..Default::default()
                }),
        );
        let hidden = workloads.len().saturating_sub(MANAGED_WORKLOAD_LIMIT);
        if hidden > 0 {
            facts.push(Fact {
                label: "Manages".into(),
                value: format!(
                    "{hidden} more {}",
                    if hidden == 1 { "workload" } else { "workloads" }
                ),
                evidence: vec![format!("{reported} · not listed here")],
                ..Default::default()
            });
        }
        Section {
            title: format!(
                "{} {}",
                provider(controller.provider),
                object_label(&controller.object)
            ),
            badge: Some(
                if controller.state == DeliveryState::Delivered
                    && self.trace.state != DeliveryState::Delivered
                {
                    Badge::ReportsDelivered
                } else {
                    Badge::State(controller.state)
                },
            ),
            open: self.open(&controller.object, None),
            note: None,
            facts,
        }
    }

    fn blocker(&self, controller: &DeliveryController, blocker: &DeliveryBlocker) -> BlockerView {
        let idle = is_idle(blocker, controller);
        let several = self.trace.controllers.len() > 1;
        let notes: Vec<_> = several
            .then(|| {
                let name = object_label(&controller.object);
                format!("{} {name}.", provider(controller.provider))
            })
            .into_iter()
            .chain(idle.then(|| "No change is known to wait for this.".to_owned()))
            .collect();
        let label = format!("Inspect {}", object_label(&blocker.inspect));
        BlockerView {
            title: blocker_title(blocker, idle),
            neutral: blocker.intentional || idle,
            message: blocker.message.clone(),
            note: (!notes.is_empty()).then(|| notes.join(" ")),
            next_eligible: blocker
                .next_eligible_at
                .as_deref()
                .map(|at| format!("Next eligible {}", zoned_timestamp(at, self.timezone))),
            evidence: blocker
                .evidence
                .iter()
                .map(|evidence| evidence_line(evidence, self.timezone))
                .collect(),
            inspect: match self.resource(&blocker.inspect, Some(controller)) {
                Some(resource) => Inspect::Open(Open { label, resource }),
                None if same_object(&blocker.inspect, &self.trace.target) => Inspect::Here,
                None => Inspect::Named(label),
            },
        }
    }

    fn sections(&self) -> Vec<Section> {
        let trace = self.trace;
        let mut sections: Vec<_> =
            trace
                .workloads
                .iter()
                .map(|workload| Section {
                    open: self.open(&workload.object, None),
                    ..workload_section(workload)
                })
                .chain(trace.controllers.iter().flat_map(|item| {
                    std::iter::once(self.controller(item)).chain(self.parents(item))
                }))
                .collect();
        if !trace.claims.is_empty() {
            let (title, note) = if trace.claims_conflict {
                (
                    "Competing claims",
                    Some(
                        "More than one controller claims this object. Each can overwrite the other.",
                    ),
                )
            } else {
                ("Ownership claim", None)
            };
            // A conflict explains the state, so it comes before what each controller reports.
            let index = if trace.claims_conflict {
                0
            } else {
                sections.len()
            };
            sections.insert(
                index,
                Section {
                    title: title.into(),
                    note,
                    facts: trace
                        .claims
                        .iter()
                        .map(|claim| Fact {
                            open: self
                                .claimant(claim)
                                .and_then(|controller| self.open(&controller.object, None)),
                            ..self.claim(provider(claim.provider), claim)
                        })
                        .collect(),
                    ..Default::default()
                },
            );
        }
        if !trace.owner_chain.is_empty() {
            sections.push(Section {
                title: "Owned by".into(),
                facts: trace
                    .owner_chain
                    .iter()
                    .map(|owner| Fact {
                        label: owner.kind.clone(),
                        value: match &owner.namespace {
                            Some(namespace) => format!("{namespace}/{}", owner.name),
                            None => owner.name.clone(),
                        },
                        note: None,
                        evidence: vec![format!(
                            "{} · metadata.ownerReferences{}",
                            basis_label(DeliveryBasis::LiveObservation),
                            owner
                                .uid
                                .as_ref()
                                .map_or_else(String::new, |uid| format!(" · UID {uid}"))
                        )],
                        open: self.open(owner, None),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            });
        }
        sections
    }
}

pub(super) fn view(trace: &DeliveryTrace, timezone: TimestampTimezone) -> View {
    let builder = Builder { trace, timezone };
    let controllers = &trace.controllers;
    View {
        blockers: controllers
            .iter()
            .flat_map(|controller| {
                controller
                    .blockers
                    .iter()
                    .map(move |item| (controller, item))
            })
            .map(|(controller, blocker)| builder.blocker(controller, blocker))
            .collect(),
        sections: builder.sections(),
        gaps: trace
            .gaps
            .iter()
            .chain(controllers.iter().flat_map(|controller| &controller.gaps))
            .map(|gap| {
                let reason = match gap.reason {
                    DeliveryGapReason::Denied => "Access denied",
                    DeliveryGapReason::Missing => "Not found",
                    DeliveryGapReason::Unavailable => "Unavailable",
                    DeliveryGapReason::Truncated => "Incomplete",
                    DeliveryGapReason::NotReported => "Not reported",
                };
                let object = gap
                    .object
                    .as_ref()
                    .map_or_else(String::new, |object| format!(" · {}", object_label(object)));
                (reason, format!("{object} · {}", gap.message))
            })
            .collect(),
        read_at: format!("Read {}", zoned_timestamp(&trace.read_at, timezone)),
    }
}

/// Images live Pods report, one row per container, image, digest and state. After an in-place edit
/// the Pod spec names an image that does not run yet, so it only stands in for a missing report.
fn workload_section(workload: &DeliveryWorkload) -> Section {
    let live = basis_label(DeliveryBasis::LiveObservation);
    let mut running: Vec<((bool, DeliveryContainer), Vec<String>)> = Vec::new();
    for pod in &workload.pods {
        for container in &pod.containers {
            let old = pod.revision == Some(kubecove_lib::models::DeliveryPodRevision::Previous);
            let pod = format!(
                "{}{}",
                object_label(&pod.object),
                if old { " (old revision)" } else { "" }
            );
            let mut shown = container.clone();
            // The kubelet can report a bare image ID, which names no image.
            shown.reported_image = shown
                .reported_image
                .filter(|reported| !reported.starts_with("sha256:"));
            if let Some(reported) = &shown.reported_image {
                shown.image.clone_from(reported);
            }
            let group = (old, shown);
            match running.iter_mut().find(|(other, _)| *other == group) {
                Some((_, pods)) => pods.push(pod),
                None => running.push((group, vec![pod])),
            }
        }
    }
    let mut facts: Vec<Fact> = running
        .into_iter()
        .map(|((_, container), pods)| {
            let count = pods.len();
            let mut note = format!(
                "{} {} in {count} {}",
                if container.init {
                    "Init container"
                } else {
                    "Container"
                },
                if container.ready {
                    "ready"
                } else {
                    "not ready"
                },
                if count == 1 { "Pod" } else { "Pods" },
            );
            if let Some(reason) = &container.reason {
                note.push_str(&format!(", {reason}"));
            }
            note.push_str(". ");
            if container.reported_image.is_none() {
                note.push_str("Image name declared, not reported. ");
            }
            let digest = container
                .image_id
                .as_deref()
                .map(|id| id.rsplit_once('@').map_or(id, |(_, digest)| digest));
            match digest {
                Some(digest) => note.push_str(&format!("Digest {}", short_hashes(digest))),
                None => note.push_str("Digest not reported."),
            }
            let mut named = pods[..count.min(EVIDENCE_POD_LIMIT)].join(", ");
            if count > EVIDENCE_POD_LIMIT {
                named.push_str(&format!(" and {} more", count - EVIDENCE_POD_LIMIT));
            }
            let mut evidence = vec![format!("{live} · {named} · {}", container.status_field())];
            if container.reported_image.is_none() {
                let list = if container.init {
                    "initContainers"
                } else {
                    "containers"
                };
                let declared = basis_label(DeliveryBasis::Declared);
                evidence.insert(
                    0,
                    format!("{declared} · {named} · spec.{list}[{}]", container.name),
                );
            }
            Fact {
                label: container.name,
                value: container.image,
                note: Some(note),
                copy_note: digest.and_then(|digest| FullText::of("digest", digest)),
                evidence,
                ..Default::default()
            }
        })
        .collect();
    let object = object_label(&workload.object);
    if workload.object.kind != "Pod" {
        facts.push(Fact {
            label: "Rollout".into(),
            value: match workload.rollout {
                DeliveryRollout::Complete => "Complete",
                DeliveryRollout::Progressing => "Progressing",
                DeliveryRollout::Failed => "Failed",
                DeliveryRollout::Unknown => "Unknown",
            }
            .into(),
            evidence: vec![format!("{live} · {object} · status")],
            ..Default::default()
        });
        facts.push(Fact {
            label: "Pod template".into(),
            value: if workload.template_images.is_empty() {
                "No images reported".into()
            } else {
                workload.template_images.join(", ")
            },
            note: Some("What Kubernetes was last told to run.".into()),
            evidence: vec![format!(
                "{} · {object} · spec.template.spec.containers",
                basis_label(DeliveryBasis::Declared)
            )],
            ..Default::default()
        });
    }
    Section {
        title: format!("Running on {object}"),
        note: match (workload.pods_truncated, workload.pods.is_empty()) {
            (true, false) => Some("The Pod list is incomplete, so other images may be running."),
            (true, true) => {
                Some("The Pods could not be read, so the running images are unverified.")
            }
            (false, true) => Some("No Pods were found."),
            (false, false) => None,
        },
        facts,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests;
