//! Actions tab of the resource detail panel, mirroring
//! `ResourceActionsTab.svelte`. Row editors collect typed deltas;
//! `review` renders the server dry-run review before execution.

use super::super::Inspector;
use super::super::controls::{Variant, button};
use super::super::detail::ResourceDetail;
use super::super::loading::LoadingDelays;
use super::state::ActionsState;
use crate::actions::{self, ActionRow, RowId};
use crate::targets::ObservedElement;
use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui;
use gpui_kit::component::input::Input;
use gpui_kit::{AnyElement, Context, Div, SharedString, Stateful, div, prelude::*, px};
use kubecove_lib::models::ResourceActionKind;

/// `rounded-full border bg-muted/30 px-2 py-1` state chip.
fn chip(text: String) -> Div {
    ui::xs(text)
        .px(px(8.))
        .py(px(4.))
        .rounded_full()
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::muted().opacity(0.3))
}

fn header(actions: &ActionsState, permissions_loading: bool) -> Div {
    let state = actions.state.as_ref();
    let chips = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .child(ui::semibold(ui::sm(format!(
            "{} actions",
            actions.resource().kind
        ))))
        .when_some(state.and_then(|state| state.replicas), |row, replicas| {
            row.child(chip(format!("Desired {replicas}")))
        })
        .when_some(state.and_then(|state| state.paused), |row, paused| {
            row.child(chip(if paused { "Paused" } else { "Running" }.into()))
        })
        .when(
            state.is_some_and(|state| !state.revisions.is_empty()),
            |row| {
                let count = state.map_or(0, |state| state.revisions.len());
                row.child(chip(format!("{count} revisions")))
            },
        )
        .when(permissions_loading, |row| {
            row.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(ui::spinner(14., Tokens::muted_foreground()))
                    .child(ui::muted(ui::xs("Loading action permissions"))),
            )
        });
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .pb(px(12.))
        .border_b_1()
        .border_color(Tokens::border())
        .child(chips)
        .child(
            Input::new(&actions.filter)
                .id("action-filter")
                .aria_label("Resource action filter")
                .prefix(ui::icon("search", 14., Tokens::muted_foreground()))
                .suffix(ui::muted(ui::text("/", 10.4, 14.)))
                .bg(Tokens::muted().opacity(0.2))
                .text_xs()
                .h(px(32.))
                .w(px(224.)),
        )
}

fn row_button(actions: &ActionsState, row: &ActionRow, cx: &mut Context<Inspector>) -> Div {
    let state = actions.state.as_ref();
    let action = actions::action_for_row(row, state);
    let disabled = !actions::allowed(state, action)
        || actions.loading()
        || (row.id == RowId::Rollback && state.is_none_or(|s| s.revisions.is_empty()));
    let expanded = actions.expanded == Some(row.id);
    let (variant, label) = match row.id {
        RowId::Delete => (Variant::Destructive, "Delete"),
        RowId::Restart => (Variant::Outline, "Restart"),
        RowId::Rollout if state.and_then(|state| state.paused) == Some(true) => {
            (Variant::Outline, "Resume")
        }
        RowId::Rollout => (Variant::Outline, "Pause"),
        RowId::Rollback if expanded => (Variant::Outline, "Close"),
        RowId::Rollback => (Variant::Outline, "Roll back"),
        _ if expanded => (Variant::Outline, "Done"),
        _ => (Variant::Outline, "Edit"),
    };
    let id = row.id;
    let button = button(variant, 24., disabled)
        .id(SharedString::from(format!("action-{}", id.key())))
        .test_support()
        .aria_label(label)
        .gap(px(6.))
        .when(!actions::allowed(state, action), |b| {
            b.child(ui::icon("lock-keyhole", 14., Tokens::muted_foreground()))
        })
        .child(label);
    let button = if disabled {
        button
    } else {
        button.on_click(cx.listener(move |this, _, window, cx| match id {
            RowId::Delete | RowId::Restart | RowId::Rollout => {
                this.review_action(action, window, cx)
            }
            _ => this.toggle_action_row(id, window, cx),
        }))
    };
    div().child(button)
}

fn action_row(
    actions: &ActionsState,
    row: &ActionRow,
    cx: &mut Context<Inspector>,
) -> ObservedElement<Stateful<Div>> {
    let state = actions.state.as_ref();
    let action = actions::action_for_row(row, state);
    let permission = actions::permission(state, action);
    let pending = actions
        .pending_labels
        .iter()
        .find(|(id, _)| *id == row.id)
        .map(|(_, label)| label.clone());
    let icon = match row.id {
        RowId::Labels => "tag",
        RowId::Annotations => "sticky-note",
        RowId::Delete => "trash-2",
        RowId::Replicas => "boxes",
        RowId::Rollout => "pause",
        RowId::Restart => "refresh-cw",
        RowId::Rollback => "rotate-ccw",
        RowId::Image => "box",
        RowId::Environment => "sliders-horizontal",
        RowId::Resources => "activity",
    };
    let danger = row.id == RowId::Delete;
    let label = if danger && actions.resource().kind == "Pod" {
        "Delete pod"
    } else {
        row.label
    };
    let mut info = div()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    ui::medium(ui::sm(label))
                        .when(danger, |text| text.text_color(Tokens::destructive())),
                )
                .when(pending.is_some(), |label| {
                    label.child(
                        ui::text("Pending", 11.2, 16.)
                            .px(px(8.))
                            .py(px(2.))
                            .rounded_full()
                            .bg(Palette::sky500(0.1))
                            .text_color(Palette::sky300()),
                    )
                }),
        )
        .when_some(
            actions.current_labels.iter().find(|(id, _)| *id == row.id),
            |info, (_, value)| info.child(ui::muted(ui::xs(value.clone())).mt(px(4.))),
        );
    if let Some(pending) = pending.clone() {
        info = info.child(ui::xs(pending).mt(px(4.)).text_color(Palette::sky300()));
    }
    if permission.is_none_or(|permission| !permission.allowed) {
        let needs = permission
            .map(|permission| permission.required_permission.clone())
            .filter(|required| !required.is_empty())
            .unwrap_or_else(|| actions::fallback_permission(action, &actions.resource().kind));
        let reason = match permission {
            Some(permission) => {
                (!permission.reason.is_empty()).then(|| format!("· {}", permission.reason))
            }
            None if actions.load.failure().is_some() => None,
            None => Some("· Permission has not been confirmed".into()),
        };
        let lock = match &reason {
            Some(reason) => format!("Requires {needs} {reason}"),
            None => format!("Requires {needs}"),
        };
        info = info.child(
            div()
                .id(SharedString::from(format!("action-lock:{}", row.id.key())))
                .test_support()
                .aria_label(lock)
                .mt(px(4.))
                .flex()
                .items_center()
                .gap(px(4.))
                .child(ui::muted(ui::xs(format!("Requires {needs}"))))
                .children(reason.map(|reason| ui::muted(ui::xs(reason)))),
        );
    }
    let controls = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .when(pending.is_some(), |controls| {
            controls.child(
                button(Variant::Ghost, 24., false)
                    .id(SharedString::from(format!(
                        "action-revert-{}",
                        row.id.key()
                    )))
                    .test_support()
                    .child("Revert")
                    .on_click(cx.listener({
                        let id = row.id;
                        move |this, _, window, cx| {
                            if let Some(actions) = this.actions_state() {
                                if id == RowId::Replicas {
                                    actions.replicas = None;
                                }
                                super::drafts::revert(&mut actions.edits, id);
                                actions.new_entries.retain(|kind, _| {
                                    !matches!(
                                        (id, kind),
                                        (
                                            RowId::Environment,
                                            super::fields::GroupKind::Environment(_)
                                        ) | (
                                            RowId::Resources,
                                            super::fields::GroupKind::Quantity(_, _)
                                        )
                                    )
                                });
                            }
                            this.reset_action_editor(window, cx);
                            this.refresh_action_labels(cx);
                        }
                    })),
            )
        })
        .child(row_button(actions, row, cx));
    let editor = (row.id == RowId::Replicas
        && actions.expanded == Some(RowId::Replicas)
        && actions::allowed(state, action))
    .then(|| {
        div()
            .mt(px(12.))
            .max_w(px(224.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(ui::muted(ui::xs("Desired replicas")))
            .child(
                Input::new(&actions.replicas_input)
                    .id("action-replicas-input")
                    .aria_label("Desired replicas")
                    .disabled(actions.loading())
                    .text_sm()
                    .h(px(32.)),
            )
    });
    div()
        .id(SharedString::from(format!("action-row-{}", row.id.key())))
        .test_support()
        .aria_label(label)
        .py(px(12.))
        .pl(px(4.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(ui::icon(
                    icon,
                    16.,
                    if danger {
                        Tokens::destructive()
                    } else {
                        Tokens::muted_foreground()
                    },
                ))
                .child(info)
                .child(controls),
        )
        .children(editor)
        .when(
            actions.expanded == Some(row.id)
                && row.id != RowId::Replicas
                && actions::allowed(state, action),
            |pane| pane.child(super::editor_view::render(actions, cx)),
        )
}

fn load_error(actions: &ActionsState, error: &str, cx: &mut Context<Inspector>) -> Div {
    let resource = actions.resource();
    let title = if error.contains(&format!("\"{}\" not found", resource.name)) {
        format!("{} not found", resource.kind)
    } else {
        "Permission check failed".to_owned()
    };
    let expanded = actions.error_expanded;
    let details = button(Variant::Ghost, 24., false)
        .id("action-error-toggle")
        .test_support()
        .aria_label("API details")
        .child(ui::icon(
            if expanded {
                "chevron-down"
            } else {
                "chevron-right"
            },
            14.,
            Palette::amber300(),
        ))
        .child("API details")
        .on_click(cx.listener(|this, _, _, cx| {
            if let Some(actions) = this.actions_state() {
                actions.error_expanded = !actions.error_expanded;
                cx.notify();
            }
        }));
    let retry = button(Variant::Outline, 28., false)
        .id("action-load-retry")
        .test_support()
        .aria_label("Retry permission check")
        .gap(px(6.))
        .child(ui::icon("refresh-cw", 14., Tokens::foreground()))
        .child("Retry check")
        .on_click(cx.listener(|this, _, window, cx| this.load_action_state(window, cx)));
    let explanation = "Permissions couldn’t be verified. All actions are locked.";
    div()
        .flex()
        .flex_none()
        .items_start()
        .gap(px(12.))
        .p(px(12.))
        .mb(px(16.))
        .rounded_lg()
        .border_1()
        .border_color(Palette::amber500(0.3))
        .bg(Palette::amber500(0.05))
        .child(ui::icon("triangle-alert", 20., Palette::amber300()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .id("action-load-error")
                        .test_support()
                        .aria_label(format!("{title} {explanation}"))
                        .role(gpui_kit::Role::Status)
                        .child(ui::semibold(ui::sm(title)))
                        .child(
                            ui::muted(ui::xs(explanation))
                                .mt(px(4.))
                                .whitespace_normal(),
                        ),
                )
                .child(div().flex().mt(px(6.)).child(details))
                .when(expanded, |col| {
                    col.child(
                        ui::xs(error.to_owned())
                            .whitespace_normal()
                            .id("action-error-details")
                            .test_support()
                            .aria_label(error.to_owned()),
                    )
                }),
        )
        .child(retry)
}

pub(in crate::inspector) fn actions_tab(
    detail: &ResourceDetail,
    loading: &LoadingDelays,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let Some(actions) = detail.actions.as_ref() else {
        return div().into_any_element();
    };
    let permissions_loading = loading
        .phase("action-permissions", actions.loading())
        .shown();
    let visible: Vec<&ActionRow> = actions
        .rows
        .iter()
        .filter(|row| row.matches(&actions.query))
        .collect();
    let mut groups: Vec<&str> = Vec::new();
    for row in &visible {
        if !groups.contains(&row.group) {
            groups.push(row.group);
        }
    }
    // `flex h-full min-h-0 flex-col overflow-auto`: the rows scroll inside the
    // tab, and the pending bar below them stays in view as the web's sticky one.
    let mut body = div()
        .id("actions-scroll")
        .test_support()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .children(
            actions
                .load
                .failure()
                .map(|error| load_error(actions, error, cx)),
        )
        .child(header(actions, permissions_loading));
    if actions.rows.is_empty() {
        body = body
            .child(ui::muted(ui::sm("Actions are not available for this resource.")).py(px(32.)));
    } else if visible.is_empty() {
        let filter = actions.filter.read(cx).value().to_string();
        body = body.child(
            ui::muted(ui::sm(format!("No action matches “{filter}”.")))
                .id("action-empty")
                .test_support()
                .aria_label(format!("No action matches “{filter}”."))
                .py(px(32.)),
        );
    }
    for group in groups {
        let rows: Vec<&&ActionRow> = visible.iter().filter(|row| row.group == group).collect();
        let last = rows.len().saturating_sub(1);
        body = body
            .when(
                !group.is_empty() && actions.resource().kind != "Pod",
                |body| {
                    body.child(
                        ui::semibold(ui::muted(ui::xs(group)))
                            .mt(px(16.))
                            .px(px(4.))
                            .pb(px(8.))
                            .border_b_1()
                            .border_color(Tokens::border()),
                    )
                },
            )
            .child(
                div()
                    .when(group.is_empty(), |d| {
                        d.border_t_1().border_color(Tokens::border())
                    })
                    .children(rows.iter().enumerate().map(|(index, row)| {
                        action_row(actions, row, cx).when(index < last, |row| {
                            row.border_b_1().border_color(Tokens::border())
                        })
                    })),
            );
    }
    if let Some(result) = &actions.result {
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .py(px(12.))
                .border_t_1()
                .border_color(Tokens::border())
                .child(ui::icon("circle-check", 16., Palette::emerald300()))
                .child(ui::muted(ui::xs("Last operation")))
                .child(
                    ui::xs(result.clone())
                        .id("action-result")
                        .test_support()
                        .aria_label(result.clone())
                        .role(gpui_kit::Role::Status),
                ),
        );
    }
    let pending = (actions.pending() > 0).then(|| {
        let can_check = actions::allowed(actions.state.as_ref(), ResourceActionKind::Edit)
            && !actions.loading();
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .px(px(12.))
            .py(px(8.))
            .border_t_1()
            .border_color(Tokens::border())
            .bg(Tokens::background())
            .shadow_sm()
            .child(ui::muted(ui::xs(format!(
                "{} pending changes",
                actions.pending()
            ))))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        button(Variant::Ghost, 24., false)
                            .id("action-discard")
                            .test_support()
                            .child("Discard")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.discard_action_drafts(window, cx);
                            })),
                    )
                    .child({
                        let check = button(Variant::Default, 24., !can_check)
                            .id("action-check")
                            .test_support()
                            .child("Check changes");
                        if can_check {
                            check.on_click(cx.listener(|this, _, window, cx| {
                                this.review_action(ResourceActionKind::Edit, window, cx)
                            }))
                        } else {
                            check
                        }
                    }),
            )
    });
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .child(body)
        .children(pending)
        .into_any_element()
}
