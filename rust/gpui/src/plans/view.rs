//! The review and the run of a Plan: context, scope and input first, then every object in
//! execution order, and the one button for the next step at the end.

use super::{Following, Lost, Phase, PlanView, model};
use crate::focus_reveal::RevealFocusExt as _;
use crate::inspector::{Variant, button, diff_pre};
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Palette, Tokens};
use crate::ui::{self, Tone};
use gpui_kit::base::A11yDisabledExt;
use gpui_kit::{
    AnyElement, ClickEvent, Context, Div, Hsla, Role, SharedString, Window, div, prelude::*, px,
};
use kubecove_lib::models::{
    PlanFailurePolicy, PlanItem, PlanItemOutcome, PlanItemOutcomeState, PlanKind, PlanObjectRef,
    PlanPreview, PlanRunState,
};
use std::time::Duration;

const ONE_BY_ONE: &str = "Objects change one by one. If one fails, earlier changes stay.";
const ONE: &str = "The object is checked again right before it changes.";
const ALWAYS_STOPS: &str = "An unconfirmed result always stops the rest.";
const START_LOST: &str = "The answer was lost, so this Plan may or may not have started. KubeCove does not start it again. Check again, and check the objects before you start a new review.";
const RUN_LOST: &str = "This run is no longer available. KubeCove will not retry unconfirmed changes. Check those objects before starting a new review.";
const UNCONFIRMED: &str = "An unconfirmed object may or may not have changed. KubeCove does not send it again. Check it before you start a new review.";
const APPLIED: &str = "Applied means that Kubernetes accepted the change. It does not show that a workload is healthy.";
const RUNS_ON: &str = "The run could not be read. It goes on without this view.";
/// How much of the digest is shown. The description has all of it.
const DIGEST: usize = 12;

fn column(gap: f32) -> Div {
    div().flex().flex_col().gap(px(gap)).min_w_0()
}

fn line(
    id: impl Into<SharedString>,
    text: impl Into<SharedString>,
    color: Hsla,
    role: Role,
) -> AnyElement {
    let text = text.into();
    ui::xs(text.clone())
        .text_color(color)
        .id(id.into())
        .test_support()
        .role(role)
        .aria_label(text)
        .into_any_element()
}

fn note(id: impl Into<SharedString>, text: impl Into<SharedString>) -> AnyElement {
    line(id, text, Tokens::muted_foreground(), Role::Note)
}

fn warning(id: impl Into<SharedString>, text: impl Into<SharedString>) -> AnyElement {
    line(id, text, Palette::amber300(), Role::Note)
}

fn alert(text: impl Into<SharedString>) -> AnyElement {
    line("plan-error", text, Tokens::destructive(), Role::Alert)
}

/// `label` in the muted first column, then the value.
fn fact(id: &'static str, label: &'static str, value: String, full: Option<String>) -> Div {
    let mono = full.is_some();
    div()
        .flex()
        .gap(px(8.))
        .min_w_0()
        .child(ui::muted(ui::xs(label)).w(px(96.)).flex_none())
        .child(
            ui::xs(value.clone())
                .flex_1()
                .min_w_0()
                .when(mono, |text| text.font_family(MONO))
                .id(id)
                .test_support()
                .aria_label(value)
                .aria_description(full.unwrap_or_else(|| label.to_owned())),
        )
}

fn facts<'a>(context: &str, targets: impl Iterator<Item = &'a PlanObjectRef>, digest: &str) -> Div {
    let short = digest.chars().take(DIGEST).collect();
    column(4.)
        .child(fact("plan-context", "Context", context.to_owned(), None))
        .child(fact("plan-scope", "Scope", model::scope(targets), None))
        .child(fact(
            "plan-digest",
            "Input digest",
            short,
            Some(digest.to_owned()),
        ))
}

/// Where a run is, and how many objects have which result.
fn status(tone: Tone, title: &'static str, counts: String) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .child(
            ui::status_badge(tone, title)
                .id("plan-status")
                .test_support()
                .role(Role::Status)
                .aria_label(title),
        )
        .child(
            ui::muted(ui::xs(counts.clone()))
                .id("plan-counts")
                .test_support()
                .role(Role::Status)
                .aria_label(counts),
        )
}

fn about(text: &'static str) -> Div {
    div().child(note("plan-about", text))
}

/// One object: its place in the order, what happens to it and its state.
fn item_row(
    index: usize,
    id: &str,
    title: String,
    (tone, state): (Tone, &'static str),
    body: Vec<AnyElement>,
) -> AnyElement {
    div()
        .flex()
        .gap(px(8.))
        .p(px(10.))
        .when(index > 0, |row| {
            row.border_t_1().border_color(Tokens::border())
        })
        .id(SharedString::from(format!("plan-item:{id}")))
        .test_support()
        .role(Role::ListItem)
        .aria_label(title.clone())
        .aria_description(state)
        .child(
            ui::muted(ui::xs((index + 1).to_string()))
                .w(px(20.))
                .flex_none(),
        )
        .child(
            column(4.)
                .flex_1()
                .child(
                    div()
                        .flex()
                        .items_start()
                        .justify_between()
                        .gap(px(8.))
                        .child(ui::medium(ui::xs(title)).flex_1().min_w_0())
                        .child(
                            ui::status_badge(tone, state)
                                .id(SharedString::from(format!("plan-item-state:{id}")))
                                .test_support()
                                .aria_label(state),
                        ),
                )
                .children(body),
        )
        .into_any_element()
}

fn items(label: &'static str, rows: Vec<AnyElement>) -> AnyElement {
    ui::panel()
        .id("plan-items")
        .test_support()
        .role(Role::List)
        .aria_label(label)
        .children(rows)
        .into_any_element()
}

fn footer(notes: Vec<AnyElement>, buttons: Vec<AnyElement>) -> Div {
    column(10.)
        .flex_none()
        .pt(px(12.))
        .border_t_1()
        .border_color(Tokens::border())
        .children(notes)
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_end()
                .gap(px(8.))
                .children(buttons),
        )
}

type Handler = fn(&mut PlanView, &mut Context<PlanView>);

impl PlanView {
    /// A button for the next step. The step often removes the button, so the view takes the focus
    /// first and the next Tab starts inside it.
    fn action(
        id: &'static str,
        label: impl Into<SharedString>,
        variant: Variant,
        enabled: bool,
        run: Handler,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = label.into();
        button(variant, 28., !enabled)
            .id(id)
            .test_support()
            .role(Role::Button)
            .aria_label(label.clone())
            .child(label)
            .when(enabled, |button| {
                button.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.focus.focus(window, cx);
                    run(this, cx);
                }))
            })
            .a11y_disabled(!enabled)
            .into_any_element()
    }

    fn policy(&self, enabled: bool, cx: &mut Context<Self>) -> Div {
        let choices = [
            (PlanFailurePolicy::Stop, "plan-policy:stop", "Stop"),
            (
                PlanFailurePolicy::Continue,
                "plan-policy:continue",
                "Continue",
            ),
        ];
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(ui::muted(ui::xs("If an object fails")).flex_none())
            .children(choices.map(|(policy, id, label)| {
                let active = self.on_failure == policy;
                let variant = if active {
                    Variant::Secondary
                } else {
                    Variant::Ghost
                };
                button(variant, 24., !enabled)
                    .id(id)
                    .test_support()
                    .role(Role::Button)
                    .aria_label(label)
                    .aria_description("If an object fails")
                    .aria_selected(active)
                    .child(label)
                    .when(enabled, |button| {
                        button.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            if this.on_failure != policy {
                                this.focus.focus(window, cx);
                                this.set_policy(policy, cx);
                            }
                        }))
                    })
                    .a11y_disabled(!enabled)
            }))
            .child(note("plan-policy-note", ALWAYS_STOPS))
    }

    fn review_item(&self, index: usize, item: &PlanItem, cx: &mut Context<Self>) -> AnyElement {
        let id = item.id.as_str();
        let mut body = vec![
            ui::xs(item.effect.clone())
                .id(SharedString::from(format!("plan-item-effect:{id}")))
                .test_support()
                .aria_label(item.effect.clone())
                .into_any_element(),
        ];
        body.extend(
            model::item_notes(item)
                .into_iter()
                .enumerate()
                .map(|(note_index, text)| note(format!("plan-item-note:{id}:{note_index}"), text)),
        );
        if model::item_diff(item).is_some() {
            let open = self.diffs.get(id);
            let title = model::item_title(item.operation, &item.target);
            let target = item.id.clone();
            body.push(
                div()
                    .flex()
                    .child(
                        button(Variant::Outline, 24., false)
                            .id(SharedString::from(format!("plan-item-diff-toggle:{id}")))
                            .test_support()
                            .role(Role::Button)
                            .aria_label(format!("Changes of {title}"))
                            .aria_expanded(open.is_some())
                            .child("Changes")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.toggle_diff(&target, cx);
                            })),
                    )
                    .into_any_element(),
            );
            if let Some(lines) = open {
                body.push(
                    ui::panel()
                        .overflow_hidden()
                        .id(SharedString::from(format!("plan-item-diff-frame:{id}")))
                        .test_support()
                        .role(Role::Group)
                        .aria_label(format!("Diff of {title}"))
                        .aria_description(
                            lines
                                .iter()
                                .map(|line| line.text.as_ref())
                                .collect::<Vec<&str>>()
                                .join("\n"),
                        )
                        .child(diff_pre(format!("plan-item-diff:{id}"), lines))
                        .into_any_element(),
                );
            }
        }
        item_row(
            index,
            id,
            model::item_title(item.operation, &item.target),
            model::review_state(item.review),
            body,
        )
    }

    fn outcome_item(index: usize, item: &PlanItemOutcome) -> AnyElement {
        let body = item
            .message
            .iter()
            .map(|message| note(format!("plan-item-message:{}", item.id), message.clone()))
            .collect();
        item_row(
            index,
            &item.id,
            model::item_title(item.operation, &item.target),
            model::outcome_state(item.state),
            body,
        )
    }

    /// The reviewed objects. While the start is on its way the review stays readable.
    fn review_body(&self, preview: &PlanPreview, cx: &mut Context<Self>) -> Div {
        let targets = preview.items.iter().map(|item| &item.target);
        let counts = match model::review_counts(preview) {
            counts if counts.is_empty() => "none".to_owned(),
            counts => counts,
        };
        let rows = preview
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| self.review_item(index, item, cx))
            .collect();
        column(12.)
            .child(facts(
                &preview.cluster_context,
                targets,
                &preview.input_digest,
            ))
            .child(fact("plan-objects", "Objects", counts, None))
            .children(
                preview
                    .notices
                    .iter()
                    .enumerate()
                    .map(|(index, text)| warning(format!("plan-warning:{index}"), text.clone())),
            )
            .child(items("Plan objects", rows))
    }

    fn review_phase(
        &self,
        preview: &PlanPreview,
        error: Option<&str>,
        starting: bool,
        cx: &mut Context<Self>,
    ) -> (Div, Div, Div) {
        let confirmable = preview.review_id.is_some();
        let several = preview.items.len() > 1;
        let mut notes = Vec::new();
        if confirmable {
            // The backend always stops a definition Plan at the first failure.
            if several && preview.kind == PlanKind::GitOpsDefinition {
                notes.push(note(
                    "plan-policy-fixed",
                    "This Plan stops at the first failure.",
                ));
            } else if several {
                notes.push(self.policy(!starting, cx).into_any_element());
            }
            let left_out = if model::leaves_out(preview) {
                "Only ready objects are sent. "
            } else {
                ""
            };
            let order = if several { ONE_BY_ONE } else { ONE };
            notes.push(note("plan-order", format!("{left_out}{order}")));
            if let Some(loss) = model::data_loss(preview) {
                notes.push(warning("plan-data-loss", loss));
            }
        } else {
            let reason = preview
                .blocked_reason
                .clone()
                .unwrap_or_else(|| "There is nothing to change.".into());
            notes.push(line(
                "plan-blocked",
                reason,
                Palette::amber300(),
                Role::Status,
            ));
        }
        notes.extend(error.map(|error| alert(error.to_owned())));
        let mut buttons = vec![Self::action(
            "plan-cancel",
            "Cancel",
            Variant::Outline,
            !starting,
            Self::close,
            cx,
        )];
        if confirmable {
            let variant = if model::destructive(preview) {
                Variant::Destructive
            } else {
                Variant::Default
            };
            let label = if starting {
                "Starting".into()
            } else {
                model::confirm_label(preview)
            };
            buttons.push(Self::action(
                "plan-confirm",
                label,
                variant,
                !starting,
                Self::start,
                cx,
            ));
        } else {
            buttons.push(Self::action(
                "plan-review-again",
                "Review again",
                Variant::Default,
                true,
                Self::review,
                cx,
            ));
        }
        (
            about("Nothing has changed yet. Check the objects and their order."),
            self.review_body(preview, cx),
            footer(notes, buttons),
        )
    }

    fn lost_phase(&self, lost: &Lost, cx: &mut Context<Self>) -> (Div, Div, Div) {
        let looking = lost.look.is_some();
        let mut text = START_LOST.to_owned();
        for more in [&lost.refusal, &lost.error].into_iter().flatten() {
            text.push(' ');
            text.push_str(more);
        }
        let buttons = vec![
            Self::action(
                "plan-close",
                "Close",
                Variant::Outline,
                true,
                Self::close,
                cx,
            ),
            Self::action(
                "plan-look-again",
                "Check again",
                Variant::Default,
                !looking,
                Self::look_for_run,
                cx,
            ),
        ];
        (
            about("It is not known whether this Plan started."),
            self.review_body(&lost.preview, cx),
            footer(vec![alert(text)], buttons),
        )
    }

    fn run_phase(following: &Following, cx: &mut Context<Self>) -> (Div, Div, Div) {
        let run = &following.run;
        let (tone, title) = model::run_title(run, following.lost);
        let has = |state: PlanItemOutcomeState| run.items.iter().any(|item| item.state == state);
        let mut notes = Vec::new();
        if following.lost {
            notes.push(alert(RUN_LOST));
        } else if has(PlanItemOutcomeState::Unconfirmed) {
            notes.push(warning("plan-unconfirmed", UNCONFIRMED));
        }
        if has(PlanItemOutcomeState::Applied) {
            notes.push(note("plan-applied", APPLIED));
        }
        if let Some(error) = &following.contact {
            notes.push(alert(format!("{RUNS_ON} {error}")));
        }
        if let Some(error) = &following.stop_error {
            notes.push(line(
                "plan-stop-error",
                error.clone(),
                Tokens::destructive(),
                Role::Alert,
            ));
        }
        let active = following.active();
        let mut buttons = Vec::new();
        if following.contact.is_some() {
            buttons.push(Self::action(
                "plan-check",
                "Check again",
                Variant::Outline,
                true,
                |this, cx| this.poll(Duration::ZERO, cx),
                cx,
            ));
        }
        buttons.push(Self::action(
            "plan-close",
            if active { "Hide" } else { "Close" },
            Variant::Outline,
            true,
            Self::close,
            cx,
        ));
        if active {
            notes.push(note(
                "plan-controls",
                "Hide keeps the run going. Stop finishes the current object and skips the rest.",
            ));
            let label = if run.state == PlanRunState::Stopping || following.stop.is_some() {
                "Stopping"
            } else {
                "Stop after this object"
            };
            buttons.push(Self::action(
                "plan-stop",
                label,
                Variant::Destructive,
                following.can_stop(),
                Self::stop,
                cx,
            ));
        }
        let rows = run
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| Self::outcome_item(index, item))
            .collect();
        let body = column(12.)
            .child(facts(
                &run.cluster_context,
                run.items.iter().map(|item| &item.target),
                &run.input_digest,
            ))
            .child(fact(
                "plan-started",
                "Started",
                run.started_at.clone(),
                None,
            ))
            .when_some(run.finished_at.as_ref(), |body, end| {
                body.child(fact("plan-ended", "Ended", end.clone(), None))
            })
            .child(items("Plan results", rows));
        (
            status(tone, title, model::run_counts(run)),
            body,
            footer(notes, buttons),
        )
    }

    fn refused_phase(&self, message: &str, cx: &mut Context<Self>) -> (Div, Div, Div) {
        let buttons = vec![
            Self::action(
                "plan-close",
                "Close",
                Variant::Outline,
                true,
                Self::close,
                cx,
            ),
            Self::action(
                "plan-review-again",
                "Review again",
                Variant::Default,
                self.source.is_some(),
                Self::review,
                cx,
            ),
        ];
        (
            about("This Plan did not start."),
            column(0.).child(alert(message.to_owned())),
            footer(Vec::new(), buttons),
        )
    }

    fn checking_phase(cx: &mut Context<Self>) -> (Div, Div, Div) {
        let body = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(ui::spinner(14., Tokens::muted_foreground()))
            .child(note(
                "plan-checking",
                "Checking every object with the API server. Nothing changes.",
            ));
        let cancel = Self::action(
            "plan-cancel",
            "Cancel",
            Variant::Outline,
            true,
            Self::close,
            cx,
        );
        (column(0.), body, footer(Vec::new(), vec![cancel]))
    }
}

impl Render for PlanView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (head, body, foot) = match &self.phase {
            Phase::Checking { .. } => Self::checking_phase(cx),
            Phase::Refused { message } => self.refused_phase(message, cx),
            Phase::Review { preview, error } => {
                self.review_phase(preview, error.as_deref(), false, cx)
            }
            Phase::Starting { preview, .. } => self.review_phase(preview, None, true, cx),
            Phase::Lost(lost) if !lost.looked => self.review_phase(&lost.preview, None, true, cx),
            Phase::Lost(lost) => self.lost_phase(lost, cx),
            Phase::Run(following) => Self::run_phase(following, cx),
        };
        let title = self.title();
        column(12.)
            .flex_auto()
            .min_h_0()
            .font_family(crate::theme::SANS)
            .text_color(Tokens::foreground())
            .child(
                column(6.)
                    .flex_none()
                    .child(ui::heading(title.clone(), 14., 20.))
                    .child(head)
                    .children(
                        self.remark
                            .clone()
                            .map(|remark| warning("plan-remark", remark)),
                    ),
            )
            .child(
                div()
                    .id("plan-scroll")
                    .test_support()
                    .flex()
                    .flex_col()
                    .flex_auto()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body.flex_none())
                    .reveal_focus_in(&self.scroll),
            )
            .child(foot)
            .id("plan-view")
            .test_support()
            .track_focus(&self.focus)
            .aria_label(title)
    }
}
