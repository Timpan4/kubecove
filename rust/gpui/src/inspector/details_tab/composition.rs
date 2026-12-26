//! Which Details section comes first, and which one states a cause that several of them know.
//! `details-composition.ts` makes the same choices.

use super::super::Inspector;
use super::super::detail::{Detail, ResourceDetail};
use super::super::exec::details_uid;
use super::super::resource_profile::needs_attention;
use super::image_pull::{self, PullEvidence};
use crate::incident::IncidentSignal;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{
    AnyElement, App, Context, Div, FocusHandle, Role, ScrollAnchor, ScrollHandle, SharedString,
    div, prelude::*, px,
};
use kubecove_lib::models::{
    DeliveryBlocker, DeliveryBlockerKind, DeliveryState, DeliveryTrace, FluxAutomationTrace,
    FluxImageStepState, FluxTraceObject, JobState, PathFinding, PathFindingSeverity,
    ProfileLinkState, RequestPath, ResourceProfile, RolloutDiagnosis, RolloutFailure, RolloutState,
    StorageDiagnosis, StorageSeverity, WorkloadDiagnosis,
};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::inspector) enum SectionId {
    Storage,
    ImagePull,
    Diagnosis,
    Rollout,
    RequestPath,
    Gateway,
    Automation,
    Delivery,
    Profile,
    Consumers,
    Capacity,
    MetricHistory,
    WorkloadCost,
    DebugContainers,
    ContainerFiles,
}

use SectionId::*;

/// Nearest the failing object first. Delivery comes after them: a hold explains a delay, not a
/// broken Pod. What uses a source says nothing about the source itself, so that list never
/// explains a problem.
const SECTION_ORDER: [SectionId; 15] = [
    Storage,
    ImagePull,
    Diagnosis,
    Rollout,
    Profile,
    RequestPath,
    Gateway,
    Automation,
    Delivery,
    Consumers,
    Capacity,
    MetricHistory,
    WorkloadCost,
    DebugContainers,
    ContainerFiles,
];

impl SectionId {
    pub(in crate::inspector) fn title(self) -> &'static str {
        match self {
            Storage => "Storage diagnosis",
            ImagePull => "Image pull evidence",
            Diagnosis => "Diagnosis",
            Rollout => "Rollout diagnosis",
            RequestPath => "Configured path",
            Gateway => "Gateway API evidence",
            Automation => "Automation path",
            Delivery => "Delivery",
            Profile => "Profile",
            Consumers => "Used by",
            Capacity => "Capacity",
            MetricHistory => "Metric history",
            WorkloadCost => "Workload cost",
            DebugContainers => "Debug containers",
            ContainerFiles => "Container files",
        }
    }
}

/// The focus of each section link and evidence disclosure, by element ID.
#[derive(Clone, Default)]
pub(in crate::inspector) struct ControlFocus(Rc<RefCell<HashMap<String, FocusHandle>>>);

impl ControlFocus {
    fn get(&self, id: &str, cx: &App) -> FocusHandle {
        self.0
            .borrow_mut()
            .entry(id.to_owned())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }
}

/// Where each section was drawn, so that a link can scroll and move the focus to it.
pub(in crate::inspector) struct SectionAnchors {
    anchors: [(ScrollAnchor, FocusHandle); SECTION_ORDER.len()],
    pub(in crate::inspector) controls: ControlFocus,
}

impl SectionAnchors {
    pub(in crate::inspector) fn new(scroll: &ScrollHandle, cx: &App) -> Self {
        Self {
            anchors: std::array::from_fn(|_| {
                (ScrollAnchor::for_handle(scroll.clone()), cx.focus_handle())
            }),
            controls: ControlFocus::default(),
        }
    }
}

/// What the reads returned so far. A read that is pending or failed is absent, so it explains
/// nothing.
pub(in crate::inspector) struct Evidence<'a> {
    /// The open object's UID, when it is known.
    pub(super) uid: Option<&'a str>,
    pub(super) storage: Option<&'a StorageDiagnosis>,
    pub(super) image_pull: Vec<PullEvidence>,
    pub(super) diagnosis: Option<&'a WorkloadDiagnosis>,
    pub(super) rollout: Option<&'a RolloutDiagnosis>,
    pub(super) request_path: Option<&'a RequestPath>,
    pub(super) gateway_problem: bool,
    pub(super) automation: Option<&'a FluxAutomationTrace>,
    pub(super) delivery: Option<&'a DeliveryTrace>,
    pub(super) profile: Option<&'a ResourceProfile>,
    pub(in crate::inspector) controls: ControlFocus,
}

impl<'a> Evidence<'a> {
    pub(super) fn new(detail: &'a ResourceDetail) -> Self {
        let uid = details_uid(&detail.data);
        Self {
            uid,
            storage: detail.storage.data(),
            image_pull: image_pull::evidence(detail),
            diagnosis: super::diagnosis::data(detail),
            rollout: detail.rollout.as_ref().and_then(|rollout| rollout.data()),
            request_path: detail.request_path.data(),
            gateway_problem: detail.gateway.problem(),
            automation: detail.flux_automation.data(),
            delivery: detail
                .delivery
                .as_ref()
                .and_then(|delivery| delivery.data()),
            // The signals describe the object that has the name now, which can be another one.
            profile: detail
                .profile
                .as_ref()
                .filter(|profile| profile.describes(uid))
                .and_then(|profile| profile.data()),
            controls: detail.sections.controls.clone(),
        }
    }

    /// Sections that explain a current problem, then the rest. The incident summary goes between.
    pub(super) fn order(&self) -> (Vec<SectionId>, Vec<SectionId>) {
        SECTION_ORDER
            .into_iter()
            .partition(|section| self.explains(*section))
    }

    fn explains(&self, section: SectionId) -> bool {
        match section {
            Storage => self
                .storage
                .is_some_and(|storage| storage.claims.iter().any(claim_fails)),
            // A debug container someone attached does not stop the Pod's own ones.
            ImagePull => self.image_pull.iter().any(|item| !item.ephemeral()),
            Diagnosis => self.diagnosis.is_some_and(diagnosis_fails),
            Rollout => self.rollout.is_some_and(|rollout| {
                matches!(
                    rollout.state,
                    RolloutState::Stuck | RolloutState::Unavailable
                ) || !rollout.failures.is_empty()
            }),
            RequestPath => self.request_path.is_some_and(path_fails),
            Gateway => self.gateway_problem,
            Automation => self.automation.is_some_and(automation_fails),
            Delivery => self.delivery.is_some_and(|trace| {
                matches!(
                    trace.state,
                    DeliveryState::Failed | DeliveryState::Blocked | DeliveryState::Held
                )
            }),
            Profile => self.profile.is_some_and(profile_fails),
            Consumers | Capacity | MetricHistory | WorkloadCost | DebugContainers
            | ContainerFiles => false,
        }
    }

    /// The section of the open object itself that quotes exactly `message`, so another one can
    /// point to it.
    pub(in crate::inspector) fn stating(&self, message: &str) -> Option<SectionId> {
        let scheduling = self.diagnosis.and_then(|data| data.scheduling.as_ref());
        let creation = self.diagnosis.and_then(|data| data.creation.as_ref());
        let conditions = scheduling
            .and_then(|report| report.condition.as_ref())
            .into_iter()
            .chain(creation.and_then(|report| report.condition.as_ref()))
            .filter_map(|condition| condition.message.as_deref());
        let events = scheduling
            .into_iter()
            .flat_map(|report| &report.events)
            .chain(creation.into_iter().flat_map(|report| &report.events))
            .map(|event| event.message.as_str());
        if conditions.chain(events).any(|quoted| quoted == message) {
            return Some(Diagnosis);
        }
        self.image_pull
            .iter()
            .any(|item| item.message.as_deref() == Some(message))
            .then_some(ImagePull)
    }

    /// Whether Rollout diagnosis states this delivery blocker's cause. Only the same field of the
    /// same object counts. Two sections that report different reasons disagree, and both keep
    /// their text.
    pub(in crate::inspector) fn rollout_states(&self, blocker: &DeliveryBlocker) -> bool {
        let Some(rollout) = self
            .rollout
            .filter(|_| blocker.kind == DeliveryBlockerKind::Rollout && self.explains(Rollout))
        else {
            return false;
        };
        blocker.evidence.iter().any(|item| {
            let Some(uid) = item.object.uid.as_deref() else {
                return false;
            };
            let deadline = item.field == "status.conditions[Progressing]"
                && rollout
                    .deployment
                    .as_ref()
                    .is_some_and(|object| object.uid == uid)
                && rollout.conditions.iter().any(|condition| {
                    condition.condition_type == "Progressing"
                        && condition.reason.as_deref() == Some("ProgressDeadlineExceeded")
                });
            deadline
                || rollout.failures.iter().any(|failure| {
                    let list = if failure.init_container {
                        "initContainerStatuses"
                    } else {
                        "containerStatuses"
                    };
                    let container = failure.container.as_deref().unwrap_or_default();
                    item.field == format!("status.{list}[{container}].state")
                        && blocker
                            .message
                            .ends_with(&format!(" reports {}", failure.reason))
                        && failure.pods.iter().any(|pod| pod.uid == uid)
                })
        })
    }

    /// Whether a section above the incident summary already states this signal.
    pub(in crate::inspector) fn states_signal(&self, signal: &IncidentSignal) -> bool {
        // An ephemeral container's failed pull alone keeps its evidence below the summary.
        let pulls = if self.explains(ImagePull) {
            self.image_pull.as_slice()
        } else {
            &[]
        };
        if signal.label == "Status" {
            return pulls.iter().any(|item| item.reason == signal.value);
        }
        if signal.source == "container" {
            let pull = |item: &PullEvidence| signal.label == format!("{} waiting", item.container);
            return pulls.iter().any(pull)
                || self
                    .rollout
                    .filter(|_| self.explains(Rollout))
                    .is_some_and(|rollout| {
                        rollout
                            .failures
                            .iter()
                            .any(|failure| quotes(failure, signal, self.uid))
                    });
        }
        if signal.label != "Condition" {
            return false;
        }
        // The sections and the signals come from separate reads, so they can report different states.
        let same = |kind: &str, status: &str, reason: Option<&str>| {
            let reason = reason.map_or(String::new(), |reason| format!(" · {reason}"));
            signal
                .value
                .strip_prefix(&format!("{kind}={status}{reason}"))
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(" · since "))
        };
        let diagnosed = self
            .diagnosis
            .filter(|_| self.explains(Diagnosis))
            .is_some_and(|data| {
                let scheduling = data.scheduling.as_ref().and_then(|x| x.condition.as_ref());
                let creation = data.creation.as_ref().and_then(|x| x.condition.as_ref());
                let job = data.job.as_ref().and_then(|x| x.condition.as_ref());
                [scheduling, creation, job]
                    .into_iter()
                    .flatten()
                    .any(|condition| {
                        same(
                            &condition.condition_type,
                            &condition.status,
                            condition.reason.as_deref(),
                        )
                    })
            });
        // The conditions a profile shows are always the open object's own.
        let profiled = self
            .profile
            .filter(|_| self.explains(Profile))
            .is_some_and(|profile| {
                profile.conditions.iter().any(|condition| {
                    needs_attention(condition)
                        && condition.status.as_deref().is_some_and(|status| {
                            same(
                                &condition.condition_type,
                                status,
                                condition.reason.as_deref(),
                            )
                        })
                })
            });
        diagnosed
            || profiled
            || self
                .rollout
                .filter(|_| self.explains(Rollout))
                // Its conditions are its Deployment's. A Pod can report the same for its own reason.
                .filter(|rollout| {
                    let deployment = rollout.deployment.as_ref();
                    self.uid.is_some() && deployment.map(|item| item.uid.as_str()) == self.uid
                })
                .is_some_and(|rollout| {
                    rollout.conditions.iter().any(|condition| {
                        same(
                            &condition.condition_type,
                            &condition.status,
                            condition.reason.as_deref(),
                        )
                    })
                })
    }
}

/// Whether a rollout failure says exactly what the signal does about the same container of the
/// open Pod. The rollout lists the Pods of the newest revision.
fn quotes(failure: &RolloutFailure, signal: &IncidentSignal, uid: Option<&str>) -> bool {
    let (Some(container), Some(message)) = (&failure.container, &failure.message) else {
        return false;
    };
    failure.pods.iter().any(|pod| Some(pod.uid.as_str()) == uid)
        && signal.label == format!("{container} waiting")
        && signal.value == format!("{} · {message}", failure.reason)
}

/// A claim that waits for the Pod to be scheduled is an effect of the Pod's problem, not its cause.
fn claim_fails(claim: &kubecove_lib::models::StorageClaimDiagnosis) -> bool {
    claim.findings.iter().any(|finding| match finding.severity {
        StorageSeverity::Error => true,
        StorageSeverity::Warning => {
            claim.phase.as_deref() != Some("Bound")
                && finding.next.as_ref().is_none_or(|next| next.kind != "Pod")
        }
        StorageSeverity::Info => false,
    })
}

fn diagnosis_fails(data: &WorkloadDiagnosis) -> bool {
    let last_run = data.cron_job.as_ref().and_then(|cron| cron.runs.first());
    data.scheduling
        .as_ref()
        .is_some_and(|scheduling| scheduling.node.is_none())
        || data.creation.is_some()
        || data
            .job
            .as_ref()
            .is_some_and(|job| job.state == JobState::Failed || job.failed > 0)
        || last_run.is_some_and(|run| run.state == JobState::Failed || run.failed > 0)
}

fn path_fails(path: &RequestPath) -> bool {
    let fails = |finding: &PathFinding| {
        matches!(
            finding.severity,
            PathFindingSeverity::Break | PathFindingSeverity::Warning
        )
    };
    path.routes
        .iter()
        .filter_map(|route| route.finding.as_ref())
        .any(fails)
        || path
            .services
            .iter()
            .flat_map(|service| &service.findings)
            .any(fails)
}

/// What a profile reads as wrong. A denied or unavailable read is a gap, which the section shows
/// wherever it is.
fn profile_fails(profile: &ResourceProfile) -> bool {
    profile.conditions.iter().any(needs_attention)
        || profile.links.iter().any(|link| {
            matches!(
                link.state,
                ProfileLinkState::Missing | ProfileLinkState::Replaced | ProfileLinkState::Unowned
            ) || link.condition.as_ref().is_some_and(needs_attention)
        })
}

fn automation_fails(trace: &FluxAutomationTrace) -> bool {
    let fails =
        |object: &FluxTraceObject| object.facts.iter().any(super::flux_automation::fact_fails);
    trace.image_paths.iter().any(|path| {
        path.steps
            .iter()
            .any(|step| step.state == FluxImageStepState::NotDone)
            || path.objects.iter().any(fails)
    }) || trace.notification.iter().any(fails)
}

/// A section that links can scroll to.
pub(super) fn anchored(detail: &ResourceDetail, section: SectionId, content: AnyElement) -> Div {
    let (anchor, focus) = &detail.sections.anchors[section as usize];
    div().child(
        div()
            .id(SharedString::from(format!(
                "details-section:{}",
                section.title()
            )))
            .test_support()
            .anchor_scroll(Some(anchor.clone()))
            .role(Role::Group)
            // Its own name, because the section inside can have the title alone.
            .aria_label(format!("{} section", section.title()))
            .track_focus(focus)
            // The section has its own background, so the focus is a border around it.
            .m(px(-2.))
            .border_2()
            .border_color(gpui_kit::transparent_black())
            .rounded(px(8.))
            .focus_visible(|style| style.border_color(Tokens::ring()))
            .child(content),
    )
}

/// `SectionLink.svelte`: names the section that states the rest, and moves there.
pub(in crate::inspector) fn section_link(
    id: String,
    text: &str,
    section: SectionId,
    controls: &ControlFocus,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let title = section.title();
    let focus = controls.get(&id, cx);
    let label = format!("{text} {title}.");
    div()
        .flex()
        .flex_wrap()
        .gap_x(px(4.))
        .child(ui::xs(text.to_owned()).min_w_0().max_w_full())
        .child(
            ui::medium(ui::xs(title))
                .underline()
                .id(SharedString::from(format!("{id}:show")))
                .test_support()
                .aria_label(format!("Show {title}"))
                .role(Role::Link)
                .track_focus(&focus)
                .tab_index(0)
                .focus_visible(|style| style.bg(Tokens::border()))
                .cursor_pointer()
                .hover(|link| link.text_color(Tokens::muted_foreground()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Detail::Ready(detail) = &this.detail {
                        let (anchor, focus) = &detail.sections.anchors[section as usize];
                        anchor.scroll_to(window, cx);
                        window.focus(focus, cx);
                        cx.notify();
                    }
                })),
        )
        .id(SharedString::from(id))
        .test_support()
        .aria_label(label)
        .into_any_element()
}

/// `EvidenceDisclosure.svelte`: where a section's words come from, shown on request.
/// `about` tells several disclosures on one page apart.
pub(in crate::inspector) fn evidence_disclosure(
    id: String,
    about: &str,
    content: Option<Div>,
    toggle: impl Fn(&mut Inspector) + 'static,
    controls: &ControlFocus,
    cx: &mut Context<Inspector>,
) -> Div {
    let focus = controls.get(&id, cx);
    let open = content.is_some();
    div()
        .p(px(8.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::background().opacity(0.4))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .id(SharedString::from(id))
                .test_support()
                .aria_label(format!("Evidence for {about}"))
                .role(Role::Button)
                .aria_expanded(open)
                .track_focus(&focus)
                .tab_index(0)
                .focus_visible(|style| style.bg(Tokens::border()))
                .cursor_pointer()
                .child(ui::icon(
                    if open {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    12.,
                    Tokens::foreground(),
                ))
                .child(ui::medium(ui::xs("Evidence")))
                .on_click(cx.listener(move |this, _, _, cx| {
                    toggle(this);
                    cx.notify();
                })),
        )
        .children(content.map(|content| content.mt(px(8.))))
}

#[cfg(test)]
mod tests;
