//! The Users panel under My Account: the `users.kubecove.io` objects in the users
//! namespace, and their confirmed changes (ADR 0056). `UsersPanel.svelte` is the spec.
use super::Inspector;
use super::account_details::labeled;
use super::account_text::{
    ChangeKind, NAME_MISMATCH, NO_USER_OBJECT_YET, NOT_SIGNED_IN_YET, USERS_FORBIDDEN,
    groups_problem, parse_groups, person_label, user_state_text,
};
use super::controls::{Variant, button};
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{Context, Div, Window, div, prelude::*, px};
use kubecove_lib::models::{
    AppErrorKind, KubecoveUser, KubecoveUserChange, KubecoveUserState, KubecoveUserUpdate,
    KubecoveUsers,
};

/// A Users change that waits for confirmation, with the user it acts on as reviewed.
pub(super) struct UserReview {
    pub(super) name: String,
    pub(super) label: String,
    pub(super) namespace: String,
    /// The version the admin reviewed. Empty only when creating.
    pub(super) resource_version: Option<String>,
    pub(super) kind: ChangeKind,
    /// The change ends the admin's own session.
    pub(super) is_self: bool,
    pub(super) issuer: String,
    pub(super) subject: String,
}

/// `label value` on one line, with the value in monospace.
fn mono_fact(id: String, label: &'static str, value: &str) -> super::settings_page::Observed {
    labeled(
        id,
        &format!("{label} {value}"),
        div()
            .flex()
            .items_start()
            .gap(px(4.))
            .min_w_0()
            .child(ui::xs(label).flex_none())
            .child(
                ui::xs(value.to_owned())
                    .font_family(crate::theme::MONO)
                    .flex_1()
                    .min_w_0(),
            ),
    )
}

impl Inspector {
    /// Lists the users. A newer read replaces an older one.
    pub(super) fn read_users(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let read = self.backend.kubecove_users();
        self.settings.account.users_loading = true;
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, _, cx| {
                let state = &mut this.settings.account;
                state.users_loading = false;
                match result {
                    Ok(users) => {
                        state.users = Some(users);
                        state.users_error = None;
                    }
                    Err(error) => {
                        state.users = None;
                        state.users_error =
                            Some(if matches!(error.kind, AppErrorKind::Forbidden) {
                                USERS_FORBIDDEN.to_owned()
                            } else {
                                error.message
                            });
                    }
                }
                cx.notify();
            });
        });
        self.settings.account.users_read = Some(task.into());
    }

    /// Opens the confirmation for `kind` on `user`. Edit groups starts from the groups the
    /// user has now.
    fn review_user(
        &mut self,
        user: KubecoveUser,
        namespace: String,
        kind: ChangeKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.settings.account;
        state.change_error = None;
        if kind == ChangeKind::SetGroups {
            let text = user.groups.join("\n");
            state
                .groups
                .update(cx, |groups, cx| groups.set_value(text, window, cx));
        }
        state.review = Some(UserReview {
            label: person_label(user.display_name.as_deref(), &user.subject),
            name: user.name,
            namespace,
            resource_version: user.resource_version,
            kind,
            is_self: user.is_self,
            issuer: user.issuer,
            subject: user.subject,
        });
        cx.notify();
    }

    /// Sends the reviewed change. The list reads again once it applies.
    pub(super) fn confirm_user_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.settings.account;
        if state.change_call.is_some() {
            return;
        }
        let Some(review) = state.review.as_ref() else {
            return;
        };
        let change = match review.kind {
            ChangeKind::Create => KubecoveUserChange::Create {
                issuer: review.issuer.clone(),
                subject: review.subject.clone(),
            },
            ChangeKind::SetGroups => {
                let groups = parse_groups(&state.groups.read(cx).value());
                if groups_problem(&groups).is_some() {
                    return;
                }
                KubecoveUserChange::SetGroups { groups }
            }
            ChangeKind::Block => KubecoveUserChange::Block,
            ChangeKind::Unblock => KubecoveUserChange::Unblock,
            ChangeKind::SignOutEverywhere => KubecoveUserChange::SignOutEverywhere,
        };
        let update = KubecoveUserUpdate {
            name: review.name.clone(),
            resource_version: review.resource_version.clone(),
            change,
            confirmation: review.name.clone(),
        };
        self.settings.account.change_error = None;
        let read = self.backend.update_kubecove_user(update);
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.settings.account.change_call = None;
                match result {
                    Ok(_) => {
                        this.settings.account.review = None;
                        this.read_users(window, cx);
                    }
                    Err(error) => this.settings.account.change_error = Some(error.message),
                }
                cx.notify();
            });
        });
        self.settings.account.change_call = Some(task.into());
        cx.notify();
    }

    /// The Users panel: the list, its refresh, and one card per user with the changes the
    /// server's permissions allow.
    pub(super) fn users_panel(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.settings.account;
        let refresh = state.users.is_some();
        let mut panel = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .w_full()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(labeled(
                        "users-heading".into(),
                        "Users",
                        ui::semibold(ui::text("Users", 16., 24.)),
                    ))
                    .when(refresh, |header| {
                        header.child(
                            button(Variant::Outline, 24., state.users_loading)
                                .id("settings-button:Refresh users")
                                .test_support()
                                .aria_label("Refresh users")
                                .child(ui::xs("Refresh users"))
                                .when(!state.users_loading, |button| {
                                    button.on_click(cx.listener(|this, _, window, cx| {
                                        this.read_users(window, cx)
                                    }))
                                }),
                        )
                    }),
            );
        if let Some(error) = &state.users_error {
            let forbidden = error == USERS_FORBIDDEN;
            let text = ui::sm(error.clone());
            let text = if forbidden {
                ui::muted(text)
            } else {
                text.text_color(Tokens::destructive())
            };
            return panel
                .child(labeled("users-error".into(), error, text))
                .when(!forbidden, |panel| {
                    panel.child(
                        div().flex().child(
                            button(Variant::Outline, 24., state.users_loading)
                                .id("settings-button:Try again")
                                .test_support()
                                .aria_label("Try again")
                                .child(ui::xs("Try again"))
                                .when(!state.users_loading, |button| {
                                    button.on_click(cx.listener(|this, _, window, cx| {
                                        this.read_users(window, cx)
                                    }))
                                }),
                        ),
                    )
                });
        }
        let Some(users) = state.users.as_ref() else {
            return panel.child(labeled(
                "users-loading".into(),
                "Loading users…",
                ui::muted(ui::sm("Loading users…")),
            ));
        };
        let namespace_text = format!(
            "User objects in namespace {}. Changes use your own Kubernetes permissions.",
            users.namespace
        );
        panel = panel.child(labeled(
            "users-namespace".into(),
            &namespace_text,
            ui::muted(ui::sm(namespace_text.clone())),
        ));
        if let Some(reason) = &users.read_only_reason {
            panel = panel.child(labeled(
                "users-read-only".into(),
                reason,
                ui::sm(reason.clone()),
            ));
        }
        if users.users.is_empty() {
            panel = panel.child(labeled(
                "users-empty".into(),
                "No users yet.",
                ui::muted(ui::sm("No users yet.")),
            ));
        }
        let mut list = div().flex().flex_col().gap(px(8.)).min_w_0();
        for (index, user) in users.users.iter().enumerate() {
            let label = person_label(user.display_name.as_deref(), &user.subject);
            let mut header = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .min_w_0()
                .child(labeled(
                    format!("user-{index}-name"),
                    &label,
                    ui::medium(ui::sm(label.clone())).truncate().min_w_0(),
                ))
                .child(labeled(
                    format!("user-{index}-state"),
                    user_state_text(user.state),
                    match user.state {
                        KubecoveUserState::Blocked => {
                            ui::status_badge(ui::Tone::Error, user_state_text(user.state))
                        }
                        KubecoveUserState::Active => {
                            ui::status_badge(ui::Tone::Neutral, user_state_text(user.state))
                        }
                        KubecoveUserState::Waiting => {
                            ui::resource_fact(ui::Tone::Neutral, user_state_text(user.state))
                        }
                    },
                ));
            if user.is_self {
                header = header.child(labeled(
                    format!("user-{index}-you"),
                    "You",
                    ui::resource_fact(ui::Tone::Neutral, "You"),
                ));
            }
            let sign_in = match (&user.last_sign_in_time, user.exists) {
                (Some(time), _) => format!(
                    "Last sign-in {}",
                    self.exact_timestamp(time).unwrap_or_else(|| time.clone())
                ),
                (None, true) => NOT_SIGNED_IN_YET.to_owned(),
                (None, false) => NO_USER_OBJECT_YET.to_owned(),
            };
            header = header.child(labeled(
                format!("user-{index}-sign-in"),
                &sign_in,
                ui::muted(ui::xs(sign_in.clone())),
            ));
            let mut card = div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .min_w_0()
                .p(px(12.))
                .rounded(px(8.))
                .border_1()
                .border_color(Tokens::border())
                .bg(Tokens::card())
                .child(header)
                .child(labeled(
                    format!("user-{index}-object"),
                    &user.name,
                    ui::muted(ui::xs(user.name.clone())).font_family(crate::theme::MONO),
                ));
            let subject = format!("{} at {}", user.subject, user.issuer);
            card = card.child(labeled(
                format!("user-{index}-subject"),
                &subject,
                ui::muted(ui::xs(subject.clone())),
            ));
            if let Some(name) = &user.kubernetes_username {
                card = card.child(mono_fact(
                    format!("user-{index}-username"),
                    "Kubernetes username:",
                    name,
                ));
            }
            if !user.groups.is_empty() {
                card = card.child(mono_fact(
                    format!("user-{index}-groups"),
                    "Groups:",
                    &user.groups.join(", "),
                ));
            }
            if !user.name_matches {
                card = card.child(labeled(
                    format!("user-{index}-mismatch"),
                    NAME_MISMATCH,
                    ui::xs(NAME_MISMATCH).text_color(Tokens::destructive()),
                ));
            }
            card = card.child(self.user_actions(user, users, &label, cx));
            list = list.child(card);
        }
        panel.child(list)
    }

    /// The change buttons one user card offers, as the server's permissions allow.
    fn user_actions(
        &self,
        user: &KubecoveUser,
        users: &KubecoveUsers,
        label: &str,
        cx: &mut Context<Self>,
    ) -> Div {
        let (can_create, can_update, assigns_groups) =
            (users.can_create, users.can_update, users.assigns_groups);
        let mut actions: Vec<(String, &'static str, ChangeKind)> = Vec::new();
        if !user.exists {
            if can_create {
                actions.push((
                    format!("Create user {label}"),
                    "Create user",
                    ChangeKind::Create,
                ));
            }
        } else if can_update {
            if assigns_groups {
                actions.push((
                    format!("Edit groups for {label}"),
                    "Edit groups",
                    ChangeKind::SetGroups,
                ));
            }
            if user.blocked {
                actions.push((format!("Unblock {label}"), "Unblock", ChangeKind::Unblock));
            } else if !user.is_self {
                actions.push((format!("Block {label}"), "Block", ChangeKind::Block));
            }
            actions.push((
                format!("Sign out {label} everywhere"),
                "Sign out everywhere",
                ChangeKind::SignOutEverywhere,
            ));
        }
        let pending = self.settings.account.change_call.is_some();
        div()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .children(actions.into_iter().map(|(aria, visible, kind)| {
                let target = user.clone();
                let namespace = users.namespace.clone();
                let variant = if kind == ChangeKind::Create {
                    Variant::Default
                } else {
                    Variant::Outline
                };
                button(variant, 24., pending)
                    .id(format!("settings-button:{aria}"))
                    .test_support()
                    .aria_label(aria)
                    .child(ui::xs(visible).when(kind == ChangeKind::Block, |text| {
                        text.text_color(Tokens::destructive())
                    }))
                    .when(!pending, |button| {
                        button.on_click(cx.listener(move |this, _, window, cx| {
                            this.review_user(target.clone(), namespace.clone(), kind, window, cx)
                        }))
                    })
            }))
    }
}
