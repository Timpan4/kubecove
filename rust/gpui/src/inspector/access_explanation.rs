//! The access explanation: a fresh decision of the API server for one operation, next to the RBAC
//! objects that were read. `AccessExplanation.svelte`. It opens inside a denied state that knows
//! its required permission, and shows below the verifier on the RBAC page.
//!
//! The objects are evidence. Only the decision says what is allowed.

mod text;

use super::port_forward_rows::xs_button;
use super::request::Query;
use super::{Inspector, area};
use crate::model::exact_timestamp;
use crate::rbac::permissions::{Identity, IdentityKind};
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Palette, Tokens};
use crate::ui;
use gpui_kit::{AnyElement, Context, Div, Role, SharedString, div, prelude::*, px};
use kubecove_lib::models::{
    AccessExplanation as Explanation, AccessExplanationRequest, RbacAccessReviewTarget,
    redact_sensitive_detail,
};
use text::{ACCESS_LIMIT, Decision, Item};

/// The place on the RBAC page. The other places are error panels.
const RBAC: &str = "rbac";

/// One operation, and the place that asks about it. Several panels can show the same denial.
#[derive(Clone, PartialEq, Eq)]
struct Question {
    place: &'static str,
    context: String,
    access: RbacAccessReviewTarget,
}

#[derive(Default)]
pub(super) struct AccessExplanation {
    /// One explanation is open at a time. Another question replaces it and cancels its read.
    asked: Option<(Question, Query<Box<Explanation>, String>)>,
}

impl AccessExplanation {
    /// Drops the answer and cancels its read, so a decision never outlives the place it was for.
    pub(super) fn close(&mut self) {
        self.asked = None;
    }

    /// Drops the answer of the RBAC page once its form names another action than `access`.
    pub(super) fn keep_only(&mut self, access: Option<&RbacAccessReviewTarget>) {
        self.asked
            .take_if(|(asked, _)| asked.place == RBAC && access != Some(&asked.access));
    }

    fn query(&self, question: &Question) -> Option<&Query<Box<Explanation>, String>> {
        let (asked, query) = self.asked.as_ref()?;
        (asked == question).then_some(query)
    }
}

impl Inspector {
    fn explain_access(&mut self, question: Question, cx: &mut Context<Self>) {
        let read = self.backend.access_explanation(AccessExplanationRequest {
            cluster_context: question.context.clone(),
            target: question.access.clone(),
            kubeconfig_env_var: None,
        });
        let read = self.timings.measure("get_access_explanation", read);
        let state = &mut self.access_explanation;
        if state.query(&question).is_none() {
            state.close();
        }
        let (_, query) = state
            .asked
            .get_or_insert_with(|| (question, Query::default()));
        query.clear_failure();
        query.start(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                // Another question would have dropped this read.
                if let Some((_, query)) = &mut this.access_explanation.asked {
                    let result = result.map(Box::new);
                    query.settle(result.map_err(|error| redact_sensitive_detail(&error.message)));
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    /// The button in a denied state, and the explanation once it is open.
    pub(super) fn denied_access_explanation(
        &self,
        panel: &'static str,
        context: &str,
        access: &RbacAccessReviewTarget,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let question = Question {
            place: panel,
            context: context.to_owned(),
            access: access.clone(),
        };
        let open = self.access_explanation.query(&question).is_some();
        let answer = open.then(|| self.access_answer(&question, None, cx));
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(8.))
            .mt(px(8.))
            .child(
                xs_button("circle-help", "Explain access", false)
                    .id(SharedString::from(format!("{panel}:explain")))
                    .test_support()
                    .aria_label("Explain access")
                    .role(Role::Button)
                    .aria_expanded(open)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.access_explanation.query(&question).is_some() {
                            this.access_explanation.close();
                            cx.notify();
                        } else {
                            this.explain_access(question.clone(), cx);
                        }
                    })),
            )
            .children(answer.map(|answer| {
                div()
                    .w_full()
                    .child(area::section("Access explanation", answer))
            }))
            .into_any_element()
    }

    /// Below the RBAC form, whose action changes while the user types. A read starts from the
    /// button, and an answer shows only for the action it was read for.
    pub(super) fn access_explanation_section(
        &self,
        context: &str,
        access: Option<&RbacAccessReviewTarget>,
        identity: Option<&Identity>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let content = match access {
            None => area::note(
                "access-explanation-note",
                "Choose an action to explain.".into(),
            ),
            Some(access) => {
                let question = Question {
                    place: RBAC,
                    context: context.to_owned(),
                    access: access.clone(),
                };
                let identity = identity.filter(|identity| !identity.name.is_empty());
                self.access_answer(&question, identity, cx)
            }
        };
        area::section("Access explanation", content)
    }

    /// The answer, a failure below it, and one button through every state.
    fn access_answer(
        &self,
        question: &Question,
        identity: Option<&Identity>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let query = self.access_explanation.query(question);
        let phase = self.loading.phase(
            &format!("access-explanation:{}", question.place),
            query.is_some_and(Query::pending),
        );
        let query = query.filter(|_| phase.ready());
        let data = query.and_then(Query::data);
        let asked = self.access_explanation.query(question).is_some();
        // The form can name someone else, but this read is always about the signed-in user.
        let signed_in = data.and_then(|data| data.identity.as_ref());
        let other = identity.filter(|identity| {
            identity.kind != IdentityKind::User
                || signed_in.is_none_or(|signed_in| signed_in.username != identity.name)
        });
        let failure = query.and_then(|query| match (query.failure(), query.refresh_error()) {
            (Some(error), _) => Some(format!("Access explanation unavailable: {error}")),
            (_, Some(error)) => Some(format!("Access check failed: {error}")),
            _ => None,
        });
        let timezone = self.persisted.preferences.timestamp_timezone;
        let older = query.is_some_and(|query| query.refresh_error().is_some());
        let status = match data {
            _ if phase.shown() => Some(area::note("access-loading", "Checking access".into())),
            Some(data) => {
                let read_at = exact_timestamp(&data.read_at, timezone);
                let read_at = read_at.unwrap_or_else(|| data.read_at.clone());
                let text = if older {
                    format!("The decision above is older. It was read {read_at}.")
                } else {
                    format!("Decision and evidence read {read_at}")
                };
                Some(area::note("access-read-at", text))
            }
            None => None,
        };
        let text = if asked {
            "Check again"
        } else {
            "Explain access"
        };
        let fetching = self
            .access_explanation
            .query(question)
            .is_some_and(Query::fetching);
        let read = {
            let question = question.clone();
            move |this: &mut Self, cx: &mut Context<Self>| this.explain_access(question.clone(), cx)
        };
        column()
            .children(other.map(|_| {
                area::note(
                    "access-own-identity",
                    "This explains the account you are signed in as. Verify access checks the identity in the form."
                        .into(),
                )
            }))
            .children(data.map_or_default(|data| explanation(data, older)))
            .when(!asked, |answer| {
                answer.child(operation("access-question", &question.access))
            })
            .children(failure.map(problem))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(area::read_button(
                        "access-read",
                        text,
                        text,
                        fetching,
                        read,
                        cx,
                    ))
                    .when(phase.shown(), |row| {
                        row.child(ui::spinner(16., Tokens::muted_foreground()))
                    })
                    .children(status),
            )
            .into_any_element()
    }
}

/// The exact operation, as `operationText` writes it.
fn operation(id: &'static str, target: &RbacAccessReviewTarget) -> AnyElement {
    let text = text::operation(target);
    line(id, &text, ui::xs(text.clone()).font_family(MONO))
}

fn column() -> Div {
    div().flex().flex_col().min_w_0().gap(px(8.))
}

/// Text the reader and the tests find by its words.
fn line(id: impl Into<SharedString>, text: &str, element: Div) -> AnyElement {
    element
        .id(id.into())
        .test_support()
        .aria_label(text.to_owned())
        .into_any_element()
}

fn problem(text: String) -> AnyElement {
    ui::xs(text.clone())
        .text_color(Tokens::destructive())
        .id("access-failure")
        .test_support()
        .role(Role::Status)
        .aria_label(text)
        .into_any_element()
}

/// The decision and its reason first, then who asked, then the evidence and what is missing from it.
fn explanation(data: &Explanation, older: bool) -> Vec<AnyElement> {
    let decision = Decision::of(data);
    let color = match decision {
        Decision::Allowed => Palette::emerald300(),
        Decision::Denied => Tokens::destructive(),
        Decision::NotAllowed | Decision::NotDecided => Palette::amber300(),
    };
    let label = if older {
        format!("Previous decision: {}", decision.label())
    } else {
        decision.label().to_owned()
    };
    let summary = if older {
        "The last check failed. Current access is unknown."
    } else {
        &data.summary
    };
    let mut parts = vec![
        line(
            "access-decision",
            &label,
            ui::semibold(ui::sm(label.clone())).text_color(color),
        ),
        operation("access-operation", &data.target),
        line("access-summary", summary, ui::xs(summary.to_owned())),
    ];
    let muted = |id: &'static str, text: String| line(id, &text, ui::muted(ui::xs(text.clone())));
    if let Some(result) = &data.decision {
        let reason = result.reason.as_ref().filter(|text| !text.is_empty());
        parts.extend(reason.map(|reason| muted("access-reason", reason.clone())));
        let error = result.evaluation_error.as_ref();
        let error = error.filter(|text| !text.is_empty());
        parts.extend(error.map(|error| {
            let element = ui::xs(error.clone()).text_color(Tokens::destructive());
            line("access-evaluation-error", error, element)
        }));
    }
    match &data.identity {
        Some(identity) => {
            let name = format!("Signed in as {}", identity.username);
            parts.push(muted("access-identity", name));
            if !identity.groups.is_empty() {
                let groups = format!("Groups: {}", identity.groups.join(", "));
                parts.push(muted("access-groups", groups));
            }
        }
        None => parts.push(muted(
            "access-identity",
            "Kubernetes did not say who you are signed in as.".into(),
        )),
    }
    parts.extend(evidence(
        "binding",
        "Bindings that name you",
        data.bindings.iter().map(text::binding).collect(),
        data.omitted_bindings,
    ));
    parts.extend(evidence(
        "role",
        "Roles that match, without an observed binding to you here",
        data.unbound_roles.iter().map(text::role).collect(),
        data.omitted_roles,
    ));
    if !data.gaps.is_empty() {
        let gaps = data.gaps.iter().enumerate().map(|(index, gap)| {
            let element = ui::xs(gap.message.clone());
            line(format!("access-gap:{index}"), &gap.message, element)
        });
        parts.push(
            column()
                .gap(px(4.))
                .p(px(8.))
                .rounded(px(8.))
                .border_1()
                .border_color(Palette::amber500(0.35))
                .bg(Palette::amber500(0.05))
                .id("access-gaps")
                .test_support()
                .role(Role::Group)
                .aria_label("Not known")
                .child(ui::semibold(ui::xs("Not known")))
                .children(gaps)
                .into_any_element(),
        );
    }
    parts.push(muted("access-limit", ACCESS_LIMIT.into()));
    parts
}

fn evidence(
    list: &'static str,
    heading: &'static str,
    items: Vec<Item>,
    omitted: usize,
) -> Option<AnyElement> {
    if items.is_empty() {
        return None;
    }
    let cards = items.into_iter().enumerate().map(|(index, item)| {
        let lines = item.lines.iter().enumerate().map(|(position, text)| {
            let id = format!("access-line:{list}:{index}:{position}");
            line(id, text, ui::xs(text.clone()))
        });
        div()
            .id(SharedString::from(format!("access-item:{list}:{index}")))
            .test_support()
            .role(Role::Group)
            .aria_label(item.title.clone())
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(4.))
            .p(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::border())
            .bg(Tokens::background().opacity(0.4))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(ui::semibold(ui::xs(item.title.clone())).min_w_0())
                    .child(line(
                        format!("access-item-label:{list}:{index}"),
                        item.label,
                        ui::muted(ui::xs(item.label)),
                    )),
            )
            .children(lines)
            .into_any_element()
    });
    let more = (omitted > 0).then(|| {
        let text = format!("{omitted} more not shown");
        let element = ui::muted(ui::xs(text.clone()));
        line(format!("access-omitted:{list}"), &text, element)
    });
    Some(
        column()
            .child(ui::semibold(ui::xs(heading)))
            .children(cards)
            .children(more)
            .into_any_element(),
    )
}
