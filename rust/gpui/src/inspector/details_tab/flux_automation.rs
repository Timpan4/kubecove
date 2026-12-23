//! The Flux image update path and notification path in the Details tab, mirroring
//! `FluxAutomationSection.svelte` and `flux-automation.ts`. The backend decides every step;
//! this only shows it.

use super::super::Inspector;
use super::super::delivery_trace::opened_uid;
use super::super::detail::{Detail, ResourceDetail};
use super::super::loading::LoadingDelays;
use super::{metadata_card, row};
use crate::model::exact_timestamp;
use crate::preferences::TimestampTimezone;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui::{self, Tone};
use gpui_kit::{Context, Div, IntoElement, SharedString, div, prelude::*, px};
use kubecove_lib::models::{
    DeliveryObjectRef, DeliveryPod, DeliveryStatusFact, FluxAutomationSupport,
    FluxAutomationTarget, FluxAutomationTrace, FluxImagePath, FluxImageStep, FluxImageStepKind,
    FluxImageStepState, FluxTraceObject, FluxTraceRole, ResourceSummary, redact_sensitive_detail,
};

/// What to trace for a Flux image or notification object, or `None` for every other resource.
fn target(resource: &ResourceSummary, uid: Option<String>) -> Option<FluxAutomationTarget> {
    let api_version = resource.api_version.as_deref()?;
    let kinds: &[&str] = match api_version.split('/').next()? {
        "image.toolkit.fluxcd.io" => &["ImageRepository", "ImagePolicy", "ImageUpdateAutomation"],
        "notification.toolkit.fluxcd.io" => &["Receiver", "Alert", "Provider"],
        _ => return None,
    };
    if !kinds.contains(&resource.kind.as_str()) {
        return None;
    }
    Some(FluxAutomationTarget {
        api_version: api_version.to_owned(),
        kind: resource.kind.clone(),
        namespace: resource.namespace.clone()?,
        name: resource.name.clone(),
        uid,
    })
}

impl Inspector {
    /// Reads the path of the open object. A resource without one starts no read.
    pub(in crate::inspector) fn load_flux_automation(&mut self, cx: &mut Context<Self>) {
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        let summary = &detail.data.summary;
        let Some(target) = target(summary, opened_uid(detail)) else {
            return;
        };
        if detail.flux_automation.fetching() {
            return;
        }
        let read = self.timings.measure(
            "get_flux_automation_trace",
            self.backend
                .flux_automation(summary.cluster.clone(), target),
        );
        // The task belongs to this detail, so another detail never receives its result.
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                if let Detail::Ready(detail) = &mut this.detail {
                    detail.flux_automation.settle(result);
                }
                cx.notify();
            });
        });
        detail.flux_automation.clear_failure();
        detail.flux_automation.start(task);
        cx.notify();
    }
}

pub(super) fn section(
    detail: &ResourceDetail,
    timezone: TimestampTimezone,
    loading: &LoadingDelays,
    cx: &mut Context<Inspector>,
) -> Option<Div> {
    let target = target(&detail.data.summary, opened_uid(detail))?;
    let title = if target.api_version.starts_with("image.") {
        "Image update path"
    } else {
        "Notification path"
    };
    let query = &detail.flux_automation;
    let trace = query.data();
    let phase = loading.phase("flux-automation", query.pending());
    let section = div().flex().flex_col().gap(px(8.)).child(header(
        title,
        trace,
        query.fetching(),
        timezone,
        cx,
    ));
    if phase.shown() {
        return Some(section.child(ui::muted(ui::xs("Reading the path…"))));
    }
    if !phase.ready() {
        return Some(section);
    }
    let failure = query
        .failure()
        .map(|error| ("The path could not be read.", error))
        .or_else(|| {
            query.refresh_error().map(|error| {
                (
                    "The path could not be refreshed. Showing the last read.",
                    error,
                )
            })
        });
    let section = section.when_some(failure, |section, (message, error)| {
        section.child(
            labeled(
                "flux-automation-error".into(),
                format!("{message} {}", redact_sensitive_detail(&error.message)),
            )
            .text_color(Tokens::destructive()),
        )
    });
    let Some(trace) = trace else {
        return Some(section);
    };
    let notes = || {
        trace.notes.iter().enumerate().map(|(index, note)| {
            labeled(format!("flux-note:{index}"), note.clone())
                .text_color(Tokens::muted_foreground())
        })
    };
    // What a notification path cannot show matters more than the objects on it.
    let leads = !trace.notification.is_empty();
    Some(
        section
            .children(
                unsupported(trace).map(|text| labeled("flux-automation-unsupported".into(), text)),
            )
            .children(
                trace
                    .image_paths
                    .iter()
                    .enumerate()
                    .map(|(index, path)| image_path(index, path, timezone)),
            )
            .children(notes().filter(|_| leads))
            .children(
                trace.notification.iter().enumerate().map(|(index, item)| {
                    object_card(&format!("notification:{index}"), item, timezone)
                }),
            )
            .when(!trace.gaps.is_empty(), |section| section.child(gaps(trace)))
            .children(notes().filter(|_| !leads)),
    )
}

fn header(
    title: &'static str,
    trace: Option<&FluxAutomationTrace>,
    fetching: bool,
    timezone: TimestampTimezone,
    cx: &mut Context<Inspector>,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(
            ui::muted(ui::caps(title, 12.))
                .id("flux-automation-title")
                .test_support()
                .aria_label(title),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .children(trace.map(|trace| {
                    ui::muted(ui::xs(format!("Read {}", time(&trace.read_at, timezone))))
                }))
                .child(
                    ui::outline_button()
                        .h(px(28.))
                        .px(px(10.))
                        .id("flux-automation-refresh")
                        .test_support()
                        .aria_label(format!("Refresh {}", title.to_lowercase()))
                        .when(fetching, |button| button.opacity(0.5))
                        .when(!fetching, |button| {
                            button
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.load_flux_automation(cx);
                                }))
                        })
                        .child(ui::xs("Refresh")),
                ),
        )
}

/// Wrapping text that the accessibility tree and the parity driver can read.
fn labeled(id: String, text: String) -> impl IntoElement + Styled {
    ui::xs(text.clone())
        .min_w_0()
        .id(SharedString::from(id))
        .test_support()
        .aria_label(text)
}

fn time(value: &str, timezone: TimestampTimezone) -> String {
    exact_timestamp(value, timezone).unwrap_or_else(|| value.to_owned())
}

fn unsupported(trace: &FluxAutomationTrace) -> Option<String> {
    let kind = &trace.object.kind;
    match trace.support {
        FluxAutomationSupport::NotInstalled => {
            Some(format!("{kind} is not installed in this cluster."))
        }
        FluxAutomationSupport::UnknownVersion => Some(format!(
            "KubeCove does not interpret {kind} at {}. The rest of this tab shows the resource as reported.",
            trace.object.api_version.as_deref().unwrap_or_default()
        )),
        FluxAutomationSupport::Supported | FluxAutomationSupport::Unavailable => None,
    }
}

fn image_path(index: usize, path: &FluxImagePath, timezone: TimestampTimezone) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            ui::semibold(ui::sm(path.summary.clone()))
                .id(format!("flux-path:{index}"))
                .test_support()
                .aria_label(path.summary.clone()),
        )
        .child(steps(index, &path.steps))
        .children(
            path.objects.iter().enumerate().map(|(item, object)| {
                object_card(&format!("path:{index}:{item}"), object, timezone)
            }),
        )
        .when(!path.pods.is_empty(), |column| {
            column.child(pods(index, &path.pods, path.pods_omitted))
        })
}

fn steps(path: usize, steps: &[FluxImageStep]) -> Div {
    let last = steps.len().saturating_sub(1);
    div()
        .px(px(12.))
        .py(px(6.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::background().opacity(0.7))
        .children(steps.iter().enumerate().map(|(index, step)| {
            let label = match step.kind {
                FluxImageStepKind::Selection => "Selection",
                FluxImageStepKind::Commit => "Commit",
                FluxImageStepKind::Fetch => "Fetch",
                FluxImageStepKind::Deployment => "Deployment",
            };
            let (tone, state) = match step.state {
                FluxImageStepState::Done => (Tone::Success, "Done"),
                FluxImageStepState::NotDone => (Tone::Warning, "Not yet"),
                FluxImageStepState::Unknown => (Tone::Neutral, "Unknown"),
            };
            div()
                .flex()
                .items_start()
                .gap(px(8.))
                .py(px(6.))
                .when(index < last, |row| {
                    row.border_b_1().border_color(Tokens::border())
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(4.))
                        .w(px(112.))
                        .flex_none()
                        .child(ui::semibold(ui::xs(label)))
                        .child(
                            ui::status_badge(tone, state)
                                .id(format!("flux-step:{path}:{label}"))
                                .test_support()
                                .aria_label(format!("{label}: {state}")),
                        ),
                )
                .child(
                    labeled(
                        format!("flux-step-text:{path}:{label}"),
                        step.message.clone(),
                    )
                    .flex_1(),
                )
        }))
}

fn name(object: &DeliveryObjectRef) -> String {
    match &object.namespace {
        Some(namespace) => format!("{namespace}/{}", object.name),
        None => object.name.clone(),
    }
}

fn object_card(id: &str, item: &FluxTraceObject, timezone: TimestampTimezone) -> Div {
    let role = match item.role {
        FluxTraceRole::Repository => "Image repository",
        FluxTraceRole::Policy => "Image policy",
        FluxTraceRole::Automation => "Update automation",
        FluxTraceRole::Source => "Source",
        FluxTraceRole::Receiver => "Receiver",
        FluxTraceRole::Requested => "Requested resource",
        FluxTraceRole::Alert => "Alert",
        FluxTraceRole::EventSource => "Event source",
        FluxTraceRole::Provider => "Provider",
    };
    metadata_card(
        &format!("{role} · {} {}", item.object.kind, name(&item.object)),
        item.facts
            .iter()
            .enumerate()
            .map(|(index, fact)| {
                row(
                    &fact.label,
                    fact_value(&format!("flux-fact:{id}:{index}"), fact, timezone),
                )
                .items_start()
            })
            .collect(),
    )
}

fn fact_value(id: &str, fact: &DeliveryStatusFact, timezone: TimestampTimezone) -> Div {
    let fails = fact_fails(fact);
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .min_w_0()
        .child(
            ui::semibold(ui::xs(fact.value.clone()))
                .when(fails, |value| value.text_color(Tokens::destructive()))
                .id(SharedString::from(id.to_owned()))
                .test_support()
                .aria_label(fact.value.clone()),
        )
        .children(
            fact.message
                .clone()
                .map(|message| labeled(format!("{id}:message"), message)),
        )
        .children(
            fact.evidence
                .recorded_at
                .as_deref()
                .map(|at| ui::muted(ui::xs(time(at, timezone)))),
        )
}

fn pods(path: usize, pods: &[DeliveryPod], omitted: usize) -> Div {
    let rows = pods
        .iter()
        .enumerate()
        .map(|(index, pod)| {
            let title = name(&pod.object);
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .py(px(6.))
                .child(
                    ui::semibold(ui::xs(title.clone()))
                        .id(format!("flux-pod:{path}:{index}"))
                        .test_support()
                        .aria_label(title),
                )
                .children(
                    pod.containers
                        .iter()
                        .enumerate()
                        .flat_map(|(item, container)| {
                            let id = format!("flux-pod:{path}:{index}:{item}");
                            let live = container
                                .reason
                                .clone()
                                .or_else(|| container.image_id.clone())
                                .unwrap_or_else(|| "No live digest reported".to_owned());
                            [
                                labeled(
                                    format!("{id}:image"),
                                    format!("{}: {}", container.name, container.image),
                                )
                                .into_any_element(),
                                labeled(format!("{id}:live"), live)
                                    .text_color(Tokens::muted_foreground())
                                    .into_any_element(),
                            ]
                        }),
                )
        })
        .collect();
    metadata_card("Pods with this image", rows).when(omitted > 0, |card| {
        card.child(ui::muted(ui::xs(format!(
            "{omitted} more Pods are not shown."
        ))))
    })
}

fn gaps(trace: &FluxAutomationTrace) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_dashed()
        .border_color(Tokens::border())
        .child(ui::muted(ui::semibold(ui::xs("Not verified"))))
        .children(
            trace
                .gaps
                .iter()
                .enumerate()
                .map(|(index, gap)| labeled(format!("flux-gap:{index}"), gap.message.clone())),
        )
}

/// A Ready condition that is False, or a Stalled one that is True.
pub(super) fn fact_fails(fact: &DeliveryStatusFact) -> bool {
    matches!(
        (fact.label.as_str(), fact.value.as_str()),
        ("Ready", "False") | ("Stalled", "True")
    )
}
