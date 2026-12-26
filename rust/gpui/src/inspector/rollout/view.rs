//! The rollout card shown in the Details tab and the incident guide.

use super::{Rollout, RolloutSlot, text};
use crate::inspector::details_tab::{Evidence, section_link};
use crate::inspector::preferences::format_timestamp;
use crate::inspector::{Inspector, detail::DetailTab, partial, surface};
use crate::preferences::TimestampTimezone;
use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui::{self, Tone};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{AnyElement, Context, Div, ElementId, SharedString, div, prelude::*, px};
use kubecove_lib::models::{
    ResourceSummary, RolloutCondition, RolloutDiagnosis, RolloutEvent, RolloutEvidence,
    RolloutFailure, RolloutFailureKind, RolloutNextStep, RolloutNextTab, RolloutObjectRef,
    RolloutRevision, RolloutState,
};

/// One wrapping line of text that tests and assistive tools can find.
pub(super) fn line<L: Into<String>>(
    element: Div,
    id: String,
    label: L,
) -> impl IntoElement + StatefulInteractiveElement + use<L> {
    element
        .w_full()
        .min_w_0()
        .id(ElementId::from(gpui_kit::SharedString::from(id)))
        .test_support()
        .aria_label(label.into())
}

pub(super) fn plain(id: String, value: &str) -> AnyElement {
    line(ui::xs(value.to_owned()), id, value).into_any_element()
}

fn source(id: String, evidence: &RolloutEvidence) -> AnyElement {
    let value = text::evidence(evidence);
    let identity = text::identity(&evidence.object);
    line(
        ui::muted(ui::text(value.clone(), crate::design::tokens::LABEL, 16.)),
        id,
        value,
    )
    .tooltip(move |window, cx| Tooltip::new(identity.clone()).build(window, cx))
    .into_any_element()
}

pub(super) fn column() -> Div {
    div().flex().flex_col().min_w_0()
}

fn boxed() -> Div {
    column()
        .gap(px(6.))
        .px(px(12.))
        .py(px(8.))
        .rounded(px(6.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::card())
}

fn row(label: &str, value: Div) -> Div {
    div()
        .flex()
        .gap(px(12.))
        .child(ui::muted(ui::xs(label.to_owned())).w(px(112.)).flex_none())
        .child(value.flex_1().min_w_0())
}

impl Inspector {
    /// The card, or `None` for a settled rollout, which has nothing to explain.
    pub(in crate::inspector) fn rollout_card(
        slot: RolloutSlot,
        rollout: Option<&Rollout>,
        evidence: Option<&Evidence>,
        timezone: TimestampTimezone,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let rollout = rollout?;
        let Some(diagnosis) = &rollout.data else {
            let message = format!(
                "Rollout diagnosis unavailable: {}",
                rollout.error.as_deref()?
            );
            return Some(
                line(
                    ui::muted(ui::xs(message.clone())),
                    "rollout-unavailable".into(),
                    message,
                )
                .into_any_element(),
            );
        };
        if matches!(
            diagnosis.state,
            RolloutState::Healthy | RolloutState::NotApplicable
        ) {
            return None;
        }
        let (label, tone) = text::state(diagnosis.state);
        let badge = if tone == Tone::Error {
            ui::status_badge(tone, label)
        } else {
            ui::outline_badge(label)
        };
        let card = column()
            .gap(px(12.))
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::border())
            .bg(Tokens::evidence())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .min_w_0()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                ui::muted(ui::caps("Rollout diagnosis", 12.))
                                    .id("rollout-title")
                                    .test_support()
                                    .aria_label("Rollout diagnosis"),
                            )
                            .child(badge.id("rollout-state").test_support().aria_label(label))
                            .children(
                                partial::rollout(&diagnosis.gaps)
                                    .map(|label| partial::badge("rollout-partial", label)),
                            ),
                    )
                    .child(
                        ui::ghost_icon("rotate-ccw", 28., 14.)
                            .id("rollout-refresh")
                            .test_support()
                            .aria_label("Refresh rollout diagnosis")
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, _| this.refresh_rollout(slot))),
                    ),
            )
            .child(line(
                ui::sm(diagnosis.summary.clone()),
                "rollout-summary".into(),
                diagnosis.summary.clone(),
            ))
            .when_some(rollout.error.as_ref(), |card, error| {
                let message = format!("Refresh failed: {error}. Showing the last result.");
                card.child(line(
                    ui::muted(ui::xs(message.clone())),
                    "rollout-refresh-error".into(),
                    message,
                ))
            })
            .child(facts(slot, &rollout.resource, diagnosis, cx))
            .children(
                diagnosis
                    .failures
                    .iter()
                    .enumerate()
                    .map(|(index, failure)| {
                        failure_card(slot, index, rollout, diagnosis, failure, evidence, cx)
                    }),
            )
            .children(diagnosis.conditions.iter().map(condition_card))
            .when(!diagnosis.gaps.is_empty(), |card| {
                card.child(
                    boxed()
                        .border_color(Palette::amber500(0.3))
                        .bg(Palette::amber500(0.05))
                        .child(ui::semibold(ui::xs("Missing evidence")))
                        .children(diagnosis.gaps.iter().enumerate().map(|(index, gap)| {
                            plain(format!("rollout-gap:{index}"), &gap.message)
                        })),
                )
            })
            .child(events(diagnosis, evidence, timezone, cx))
            .when(!diagnosis.next.is_empty(), |card| {
                card.child(
                    div().flex().flex_wrap().gap(px(8.)).children(
                        diagnosis
                            .next
                            .iter()
                            .filter(|step| {
                                step.tab != RolloutNextTab::Details
                                    || !is_open(slot, &rollout.resource, &step.object)
                            })
                            .enumerate()
                            .map(|(index, step)| next_step(slot, index, step, cx)),
                    ),
                )
            });
        Some(card.into_any_element())
    }

    fn open_rollout_object(
        &mut self,
        slot: RolloutSlot,
        object: &RolloutObjectRef,
        tab: DetailTab,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        let resource = text::resource(object);
        match slot {
            RolloutSlot::Detail => self.open_resource_on(resource, Some(tab), window, cx),
            RolloutSlot::Incident => self.inspect_resource(resource, Some(tab), window, cx),
        }
    }
}

/// The object's name as a link. Its tooltip holds the full identity.
fn object_link(
    slot: RolloutSlot,
    id: String,
    object: &RolloutObjectRef,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let label = text::object(object);
    let identity = text::identity(object);
    let target = object.clone();
    ui::medium(ui::xs(label.clone()))
        .max_w_full()
        .truncate()
        .underline()
        .id(ElementId::from(gpui_kit::SharedString::from(id)))
        .test_support()
        .aria_label(format!("Open {label}"))
        .cursor_pointer()
        .hover(|link| link.text_color(Tokens::muted_foreground()))
        .tooltip(move |window, cx| Tooltip::new(identity.clone()).build(window, cx))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.open_rollout_object(slot, &target, DetailTab::Details, window, cx)
        }))
        .into_any_element()
}

/// The details already show this object, so a link to it leads nowhere.
fn is_open(slot: RolloutSlot, resource: &ResourceSummary, object: &RolloutObjectRef) -> bool {
    slot == RolloutSlot::Detail
        && object.kind == resource.kind
        && object.name == resource.name
        // A recreated Pod can have the same name.
        && resource.uid.as_ref().is_none_or(|uid| *uid == object.uid)
}

fn facts(
    slot: RolloutSlot,
    resource: &ResourceSummary,
    diagnosis: &RolloutDiagnosis,
    cx: &mut Context<Inspector>,
) -> Div {
    let mut rows = column().gap(px(8.));
    let deployment = diagnosis.deployment.as_ref();
    if let Some(deployment) = deployment.filter(|object| !is_open(slot, resource, object)) {
        rows = rows.child(row(
            "Deployment",
            column().items_start().child(object_link(
                slot,
                "rollout-deployment".into(),
                deployment,
                cx,
            )),
        ));
    }
    let Some(replicas) = &diagnosis.replicas else {
        return rows;
    };
    rows.child(row(
        "Replicas",
        column()
            .child(plain("rollout-replicas".into(), &text::replicas(replicas)))
            .child(source("rollout-replicas-source".into(), &replicas.evidence)),
    ))
    .child(revision_row(
        slot,
        ("New revision", "new"),
        diagnosis.new_revision.as_ref(),
        "Not known",
        cx,
    ))
    .child(revision_row(
        slot,
        ("Last available", "last"),
        diagnosis.last_available.as_ref(),
        text::missing_last_available(diagnosis),
        cx,
    ))
}

fn revision_row(
    slot: RolloutSlot,
    (label, key): (&str, &str),
    revision: Option<&RolloutRevision>,
    missing: &str,
    cx: &mut Context<Inspector>,
) -> Div {
    let id = |part: &str| format!("rollout-{key}:{part}");
    let Some(revision) = revision else {
        return row(label, column().child(plain(id("missing"), missing)));
    };
    let value =
        column()
            .items_start()
            .child(plain(id("revision"), &text::revision(revision)))
            .children(
                revision.images.iter().enumerate().map(|(index, image)| {
                    plain(id(&format!("image:{index}")), &text::image(image))
                }),
            )
            .child(object_link(slot, id("object"), &revision.object, cx))
            .children(
                revision
                    .evidence
                    .iter()
                    .enumerate()
                    .map(|(index, evidence)| source(id(&format!("source:{index}")), evidence)),
            );
    row(label, value)
}

fn failure_card(
    slot: RolloutSlot,
    index: usize,
    rollout: &Rollout,
    diagnosis: &RolloutDiagnosis,
    failure: &RolloutFailure,
    evidence: Option<&Evidence>,
    cx: &mut Context<Inspector>,
) -> Div {
    let id = |part: &str| format!("rollout-failure:{index}:{part}");
    let title = text::failure_title(failure);
    let message = failure.message.as_deref();
    let message = message.filter(|_| !text::repeats_image_pull(failure));
    let image = failure.image.as_deref();
    let image = image.filter(|_| !text::names_new_image(diagnosis, failure));
    boxed()
        .relative()
        .overflow_hidden()
        .child(surface::left_rule(Tokens::destructive(), 4., 5.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(
                    ui::semibold(ui::xs(title.clone()))
                        .id(ElementId::from(gpui_kit::SharedString::from(id("title"))))
                        .test_support()
                        .aria_label(title),
                )
                .child(
                    ui::status_badge(Tone::Error, failure.reason.clone())
                        .id(ElementId::from(gpui_kit::SharedString::from(id("reason"))))
                        .test_support()
                        .aria_label(failure.reason.clone()),
                )
                .child(ui::muted(ui::xs(text::affected(failure)))),
        )
        .when_some(message, |card, message| {
            card.child(quote(id("message"), message, evidence, cx))
        })
        .when_some(image, |card, image| card.child(plain(id("image"), image)))
        .when_some(failure.last_exit.as_deref(), |card, exit| {
            card.child(plain(id("exit"), &format!("Last exit: {exit}")))
        })
        .child(source(id("source"), &failure.evidence))
        .when(
            failure.kind == RolloutFailureKind::ImagePull,
            |card| match &failure.registry_reason {
                Some(reason) => card
                    .child(plain(
                        id("registry"),
                        &format!("Registry reason: {}", reason.message),
                    ))
                    .when(reason.evidence != failure.evidence, |card| {
                        card.child(source(id("registry-source"), &reason.evidence))
                    }),
                None => card.child(plain(id("registry"), text::REGISTRY_REASON_UNAVAILABLE)),
            },
        )
        .child(
            div().flex().flex_wrap().gap(px(12.)).children(
                failure
                    .pods
                    .iter()
                    .filter(|pod| !is_open(slot, &rollout.resource, pod))
                    .enumerate()
                    .map(|(pod, object)| object_link(slot, id(&format!("pod:{pod}")), object, cx)),
            ),
        )
}

fn condition_card(condition: &RolloutCondition) -> Div {
    let id = |part: &str| format!("rollout-condition:{}:{part}", condition.condition_type);
    let title = text::condition(condition);
    boxed()
        .child(line(
            ui::semibold(ui::xs(title.clone())),
            id("title"),
            title,
        ))
        .when_some(condition.message.as_deref(), |card, message| {
            card.child(plain(id("message"), message))
        })
        .child(source(id("source"), &condition.evidence))
}

fn events(
    diagnosis: &RolloutDiagnosis,
    evidence: Option<&Evidence>,
    timezone: TimestampTimezone,
    cx: &mut Context<Inspector>,
) -> Div {
    if diagnosis.events.is_empty() {
        // A denied read is already listed as missing evidence.
        let unread = diagnosis.gaps.iter().any(|gap| gap.kind == "Event");
        let none = "No warning Events are kept for these objects.";
        return column().when(!unread, |column| {
            column.child(line(
                ui::muted(ui::xs(none)),
                "rollout-no-events".into(),
                none,
            ))
        });
    }
    column()
        .gap(px(8.))
        .child(ui::semibold(ui::xs("Warning Events")))
        .children(diagnosis.events.iter().enumerate().map(|(index, event)| {
            // With several failures, "the failure above" would not say which one.
            let stated = matches!(diagnosis.failures.as_slice(), [failure]
                if failure.message.as_deref() == Some(event.message.as_str())
                    && !text::repeats_image_pull(failure));
            event_row(index, event, stated, evidence, timezone, cx)
        }))
}

/// A reported message, or a link to the Details section that already states it.
fn quote(
    id: String,
    message: &str,
    evidence: Option<&Evidence>,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    match evidence.and_then(|evidence| Some((evidence.stating(message)?, &evidence.controls))) {
        Some((section, controls)) => section_link(id, "Same message as in", section, controls, cx),
        None => plain(id, message).into_any_element(),
    }
}

/// `stated`: the only failure above shows the same message.
fn event_row(
    index: usize,
    event: &RolloutEvent,
    stated: bool,
    evidence: Option<&Evidence>,
    timezone: TimestampTimezone,
    cx: &mut Context<Inspector>,
) -> Div {
    let id = |part: &str| format!("rollout-event:{index}:{part}");
    column()
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .child(ui::semibold(ui::xs(event.reason.clone())))
                .when_some(event.last_seen_at.as_deref(), |row, seen| {
                    // `TimestampText` at its default minute precision.
                    let time = format_timestamp(seen, timezone, "%Y-%m-%d %H:%M")
                        .unwrap_or_else(|| seen.to_owned());
                    row.child(
                        ui::muted(ui::xs(time.clone()))
                            .id(SharedString::from(id("time")))
                            .test_support()
                            .aria_label(time),
                    )
                })
                .when(event.count > 1, |row| {
                    row.child(ui::muted(ui::xs(format!("{} times", event.count))))
                }),
        )
        .child(if stated {
            plain(id("message"), "Same message as the failure above.").into_any_element()
        } else {
            quote(id("message"), &event.message, evidence, cx)
        })
        .child(source(id("source"), &event.evidence))
}

fn next_step(
    slot: RolloutSlot,
    index: usize,
    step: &RolloutNextStep,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let tab = match step.tab {
        RolloutNextTab::Details => DetailTab::Details,
        RolloutNextTab::Events => DetailTab::Events,
        RolloutNextTab::Logs => DetailTab::Logs,
        RolloutNextTab::Revisions => DetailTab::Revisions,
    };
    let target = step.object.clone();
    let identity = text::identity(&step.object);
    ui::outline_button()
        .id(("rollout-next", index))
        .test_support()
        .aria_label(step.label.clone())
        .max_w_full()
        .h(px(24.))
        .pl(px(8.))
        .pr(px(6.))
        .cursor_pointer()
        .child(
            ui::medium(ui::text(
                step.label.clone(),
                crate::design::tokens::COMPACT,
                19.5,
            ))
            .min_w_0()
            .truncate(),
        )
        .child(ui::icon("arrow-right", 12., Tokens::foreground()))
        .tooltip(move |window, cx| Tooltip::new(identity.clone()).build(window, cx))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.open_rollout_object(slot, &target, tab, window, cx)
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cases of `presentation.test.ts`.
    #[test]
    fn a_recreated_pod_with_the_open_pods_name_keeps_its_link() {
        let object = |name: &str, uid: &str| RolloutObjectRef {
            cluster: "a".into(),
            api_version: "v1".into(),
            kind: "Pod".into(),
            namespace: "shop".into(),
            name: name.into(),
            uid: uid.into(),
        };
        let mut open = text::resource(&object("web-0", "old"));
        assert!(is_open(RolloutSlot::Detail, &open, &object("web-0", "old")));
        assert!(!is_open(
            RolloutSlot::Detail,
            &open,
            &object("web-0", "new")
        ));
        assert!(!is_open(
            RolloutSlot::Detail,
            &open,
            &object("web-1", "old")
        ));
        // A row can come without a UID. Its name is all there is to compare.
        open.uid = None;
        assert!(is_open(RolloutSlot::Detail, &open, &object("web-0", "old")));
    }
}
