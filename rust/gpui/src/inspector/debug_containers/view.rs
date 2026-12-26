//! The section itself: what the last submission did, the form or the review, and every debug
//! container of the Pod with its status and Attach.

use super::super::Inspector;
use super::super::controls::{Variant, button};
use super::super::detail::ResourceDetail;
use super::state::{Answer, DebugContainers, Step};
use super::{form, model, review};
use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui::{self, Tone};
use gpui_kit::base::A11yDisabledExt;
use gpui_kit::{AnyElement, Context, Div, Hsla, SharedString, div, prelude::*, px};
use kubecove_lib::models::{DebugContainerPhase, DebugContainerStatus, DebugPodPresence};

const ABOUT: &str = "No shell in a container? A debug container brings its own image and shell. It stays in the Pod until the Pod is deleted.";
const UNIDENTIFIED: &str =
    "The identity of this Pod is unknown, so KubeCove cannot add a debug container to it.";

/// A line with its own accessible text.
pub(super) fn line(id: impl Into<SharedString>, text: String, color: Hsla) -> AnyElement {
    let id: SharedString = id.into();
    let text = SharedString::from(text);
    ui::xs(text.clone())
        .w_full()
        .min_w_0()
        .text_color(color)
        .id(id)
        .test_support()
        .aria_label(text)
        .into_any_element()
}

pub(super) fn note(id: &'static str, text: String) -> AnyElement {
    line(id, text, Tokens::muted_foreground())
}

pub(super) fn alert(id: &'static str, text: String) -> impl IntoElement + use<> {
    let text = SharedString::from(text);
    ui::xs(text.clone())
        .w_full()
        .min_w_0()
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::destructive().opacity(0.4))
        .bg(Tokens::destructive().opacity(0.1))
        .text_color(Tokens::destructive())
        .id(id)
        .test_support()
        .role(gpui_kit::Role::Alert)
        .aria_label(text)
}

impl Inspector {
    /// The section, or `None` for an object that is not a Pod.
    pub(in crate::inspector) fn debug_containers_section(
        &self,
        detail: &ResourceDetail,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let debug = detail.debug_containers.as_ref()?;
        let section = div()
            .id("area-section:Debug containers")
            .test_support()
            .role(gpui_kit::Role::Region)
            .aria_label("Debug containers")
            .anchor_scroll(Some(debug.anchor.clone()))
            .flex()
            .flex_col()
            .gap(px(12.))
            .w_full()
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::border())
            .bg(Tokens::background().opacity(0.7));
        if !debug.identified() {
            return Some(
                section
                    .child(ui::caps("Debug containers", 12.))
                    .child(note("debug-unidentified", UNIDENTIFIED.into()))
                    .into_any_element(),
            );
        }
        let key = debug.key();
        let submitting = self.debug_submitting(&key);
        let locked = self.debug_locked(debug) || debug.presence != DebugPodPresence::Current;
        let answered = self.debug_answer(&key);
        let query = &debug.state;
        let loading = self
            .loading
            .phase("debug-containers", query.pending() && query.fetching());
        let idle = debug.form.is_none() && matches!(debug.step, Step::Idle) && !submitting;
        let failure = query.failure().or(query.refresh_error());
        let progress = if submitting {
            Some("Adding the debug container")
        } else if debug.checking() {
            Some("Checking the debug container with the API server")
        } else if loading.shown() {
            Some("Reading what this Pod allows")
        } else {
            None
        };
        // The form comes back after a refusal, so it waits behind the review and the write.
        let setup = if submitting {
            None
        } else {
            review::step(debug, locked, cx)
                .or_else(|| form::view(debug, locked || debug.checking(), cx))
        };
        Some(
            section
                .child(header(idle && !locked, cx))
                .child(ui::muted(ui::xs(ABOUT)).w_full().min_w_0())
                .children(answered.map(|answer| submission(answer, debug)))
                .children(failure.filter(|_| loading.ready()).map(|error| {
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(8.))
                        .child(alert("debug-error", error.message.clone()))
                        .when(!error.message.contains("The Pod was replaced."), |column| {
                            column.child(small_button(
                                "debug-retry",
                                "Retry",
                                query.fetching(),
                                cx,
                                Inspector::read_debug_containers,
                            ))
                        })
                }))
                .children(progress.map(|text| note("debug-progress", text.into())))
                .children(setup)
                .children(self.debug_container_list(debug, answered, cx))
                .into_any_element(),
        )
    }

    fn debug_container_list(
        &self,
        debug: &DebugContainers,
        answered: Option<&Answer>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let missing = answered
            .filter(|answer| {
                answer.unconfirmed
                    && debug.checked
                    && debug.presence == DebugPodPresence::Current
                    && debug.container(&answer.container).is_none()
            })
            .map(|answer| model::missing_text(&answer.container));
        if debug.containers.is_empty() && answered.is_none() {
            return None;
        }
        // A refused read of the Pod already says that it was replaced.
        let presence = model::presence_text(debug.presence).filter(|_| {
            debug
                .state
                .failure()
                .or(debug.state.refresh_error())
                .is_none()
        });
        let current = debug.presence == DebugPodPresence::Current;
        let host_processes = debug.state.data().is_some_and(|state| state.host_processes);
        let rows: Vec<_> = debug
            .containers
            .iter()
            .map(|status| row(status, current, host_processes, cx))
            .collect();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(presence.map(|text| alert("debug-presence", text.into())))
                .children(debug.check_error.as_ref().map(|error| {
                    alert(
                        "debug-check-error",
                        format!("The status could not be read. {error}"),
                    )
                }))
                .children(missing.map(|text| note("debug-missing", text)))
                .children(rows)
                .child(div().flex().child(small_button(
                    "debug-check",
                    "Check again",
                    false,
                    cx,
                    Inspector::check_debug_containers,
                ))),
        )
    }
}

fn small_button(
    id: &'static str,
    label: &'static str,
    disabled: bool,
    cx: &mut Context<Inspector>,
    run: fn(&mut Inspector, &mut Context<Inspector>),
) -> impl IntoElement + use<> {
    button(Variant::Outline, 24., disabled)
        .id(id)
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(label)
        .child(label)
        .when(!disabled, |button| {
            button.on_click(cx.listener(move |this, _, _, cx| run(this, cx)))
        })
        .a11y_disabled(disabled)
}

fn header(can_open: bool, cx: &mut Context<Inspector>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(ui::caps("Debug containers", 12.))
        .when(can_open, |header| {
            header.child(
                button(Variant::Outline, 24., false)
                    .id("debug-open")
                    .test_support()
                    .role(gpui_kit::Role::Button)
                    .aria_label("Debug container…")
                    .child("Debug container…")
                    .on_click(cx.listener(|this, _, window, cx| this.open_debug_form(window, cx))),
            )
        })
}

/// What Kubernetes answered. The rows below it say what the container does.
fn submission(answer: &Answer, debug: &DebugContainers) -> impl IntoElement + use<> {
    let found = answer.unconfirmed && debug.container(&answer.container).is_some();
    let (title, border, background) = if found {
        (
            "Debug container found",
            Tokens::border(),
            Tokens::background().opacity(0.7),
        )
    } else if answer.unconfirmed {
        (
            "Result unconfirmed",
            Palette::amber500(0.35),
            Palette::amber500(0.05),
        )
    } else {
        (
            "Debug container added",
            Tokens::border(),
            Tokens::background().opacity(0.7),
        )
    };
    let message = if found {
        format!("A later read shows {} in the Pod.", answer.container)
    } else if answer.unconfirmed && debug.checked {
        "KubeCove did not resend the request.".to_owned()
    } else {
        answer.message.clone()
    };
    div()
        .id("debug-submission")
        .test_support()
        .role(gpui_kit::Role::Status)
        .aria_label(title)
        .aria_description(message.clone())
        .flex()
        .flex_col()
        .gap(px(4.))
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(border)
        .bg(background)
        .child(ui::semibold(ui::xs(title)))
        .child(ui::xs(message).w_full().min_w_0())
}

fn row(
    status: &DebugContainerStatus,
    current: bool,
    host_processes: bool,
    cx: &mut Context<Inspector>,
) -> impl IntoElement + use<> {
    let name = status.name.clone();
    let text = model::status_text(status);
    let tone = match status.phase {
        _ if status.failing => Tone::Error,
        DebugContainerPhase::Running => Tone::Success,
        _ => Tone::Neutral,
    };
    let facts = model::container_facts(status, host_processes);
    let disabled = !current || !status.attachable;
    let container = name.clone();
    let attach = button(Variant::Outline, 24., disabled)
        .id(SharedString::from(format!("debug-attach:{name}")))
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(format!("Attach to {name}"))
        .child("Attach")
        .when(!disabled, |button| {
            button.on_click(cx.listener(move |this, _, window, cx| {
                this.start_debug_attach(container.clone(), window, cx);
            }))
        })
        .a11y_disabled(disabled);
    div()
        .id(SharedString::from(format!("debug-container:{name}")))
        .test_support()
        .role(gpui_kit::Role::Group)
        .aria_label(name.clone())
        .flex()
        .items_start()
        .justify_between()
        .gap(px(12.))
        .py(px(8.))
        .border_t_1()
        .border_color(Tokens::border())
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(ui::medium(ui::xs(name.clone())))
                        .child(
                            ui::status_badge(tone, text.clone())
                                .id(SharedString::from(format!("debug-status:{name}")))
                                .test_support()
                                .role(gpui_kit::Role::Status)
                                .aria_label(text),
                        ),
                )
                .child(line(
                    format!("debug-facts:{name}"),
                    facts,
                    Tokens::muted_foreground(),
                ))
                .children(status.message.clone().map(|message| {
                    let color = if status.failing {
                        Tokens::destructive()
                    } else {
                        Tokens::muted_foreground()
                    };
                    line(format!("debug-message:{name}"), message, color)
                }))
                .when(matches!(status.reason.as_deref(), Some("ImagePullBackOff" | "ErrImagePull")), |column| {
                    column.child(note("debug-pull-help", "Check the image name and registry access. To use another image, add a new debug container.".into()))
                }),
        )
        .child(attach)
}
