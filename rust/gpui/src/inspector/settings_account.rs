//! My Account in Settings, the workspace's "No visible access" notice and "Sign out
//! everywhere" (ADR 0056). `AccountPanel.svelte` and `NoVisibleAccessNotice.svelte` are
//! the spec. The Users panel lives in `settings_users.rs`.
use super::account_details::{Details, identity_facts, ignored_groups, labeled};
use super::account_text::{
    ChangeKind, ChangeReview, GROUPS_HINT, NO_VISIBLE_ACCESS, NO_VISIBLE_ACCESS_TITLE,
    SIGN_OUT_EVERYWHERE_CONFIRM, SIGN_OUT_EVERYWHERE_MESSAGE, SIGN_OUT_EVERYWHERE_TITLE,
    account_title, groups_problem, parse_groups, read_only_text, route_text,
};
use super::controls::{Variant, button};
use super::overlay_motion::Tooltip;
use super::remote_notice;
use super::request::InFlight;
use super::settings_page::Observed;
use super::{Inspector, Page};
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Palette, Tokens};
use crate::ui;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::{AnyElement, Context, Div, Entity, Subscription, Window, div, prelude::*, px};
use kubecove_lib::models::{AccessRoute, KubecoveUsers, MyAccount};

/// The Account panel's reads and dialogs. It keeps the account it last read while a newer
/// read runs. A runtime change clears all of it, so nothing from another session stays.
pub(super) struct AccountState {
    pub(super) account: Option<MyAccount>,
    pub(super) account_error: Option<String>,
    /// The account read in flight. A newer read replaces it.
    pub(super) account_read: Option<InFlight>,
    pub(super) users: Option<KubecoveUsers>,
    pub(super) users_error: Option<String>,
    pub(super) users_read: Option<InFlight>,
    /// Whether the users read runs, which disables Refresh users.
    pub(super) users_loading: bool,
    /// The Users change that waits for confirmation.
    pub(super) review: Option<super::settings_users::UserReview>,
    pub(super) change_error: Option<String>,
    /// The Users change in flight. The dialog is busy while it runs.
    pub(super) change_call: Option<InFlight>,
    /// The "Sign out everywhere" confirmation for this person.
    pub(super) confirming_sign_out: bool,
    pub(super) sign_out_error: Option<String>,
    /// The groups edited in the change dialog.
    pub(super) groups: Entity<TextareaState>,
    /// Hides the "No visible access" notice until the next runtime change.
    pub(super) dismissed: bool,
    _subscriptions: Vec<Subscription>,
}

impl AccountState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Inspector>) -> Self {
        let groups = cx.new(|cx| TextareaState::new(window, cx).rows(3));
        let subscriptions =
            vec![cx.subscribe_in(&groups, window, |_, _, _: &InputEvent, _, cx| cx.notify())];
        Self {
            account: None,
            account_error: None,
            account_read: None,
            users: None,
            users_error: None,
            users_read: None,
            users_loading: false,
            review: None,
            change_error: None,
            change_call: None,
            confirming_sign_out: false,
            sign_out_error: None,
            groups,
            dismissed: false,
            _subscriptions: subscriptions,
        }
    }

    /// Forgets everything read for the previous runtime. The groups field keeps its entity.
    pub(super) fn clear(&mut self) {
        self.account = None;
        self.account_error = None;
        self.account_read = None;
        self.users = None;
        self.users_error = None;
        self.users_read = None;
        self.users_loading = false;
        self.review = None;
        self.change_error = None;
        self.change_call = None;
        self.confirming_sign_out = false;
        self.sign_out_error = None;
        self.dismissed = false;
    }
}

/// How a confirmation dialog looks now.
struct DialogState {
    error: Option<String>,
    pending: bool,
    destructive: bool,
    /// The edited value has a problem, so it cannot be confirmed.
    blocked: bool,
}

/// A card of the account panel, `rounded-md border bg-card p-3`.
fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .min_w_0()
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::card())
}

/// My Account's header row, `SettingsRow.svelte`, with its title and description as labels.
fn account_header(title: &str, description: &str, control: Option<AnyElement>) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::card())
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(4.))
                .child(labeled(
                    "account-header-title".into(),
                    title,
                    ui::medium(ui::sm(title.to_owned())).line_height(px(20.)),
                ))
                .child(labeled(
                    "account-header-description".into(),
                    description,
                    ui::muted(ui::xs(description.to_owned())).line_height(px(18.)),
                )),
        )
        .child(div().flex().flex_none().children(control))
}

/// The warning surface both No-visible-access notices use.
fn warning_surface() -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .min_w_0()
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Palette::amber500(0.4))
        .bg(Palette::amber500(0.1))
        .text_color(Palette::amber200())
}

impl Inspector {
    /// Reads My Account. The newest read wins, and a users read follows when the person
    /// has a users namespace.
    pub(super) fn read_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let read = self.backend.my_account(None);
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(account) => {
                        let namespace = account
                            .user
                            .as_ref()
                            .is_some_and(|user| user.users_namespace.is_some());
                        this.settings.account.account = Some(account);
                        this.settings.account.account_error = None;
                        if namespace {
                            this.read_users(window, cx);
                        } else {
                            this.settings.account.users = None;
                            this.settings.account.users_error = None;
                        }
                    }
                    Err(error) => this.settings.account.account_error = Some(error.message),
                }
                cx.notify();
            });
        });
        self.settings.account.account_read = Some(task.into());
    }

    /// Forgets the account and users of the previous session. They are read again only while
    /// Settings is open or the remote is live, as the web reads them on mount and while its
    /// session is open.
    pub(super) fn reset_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.account.clear();
        let remote = self.settings.integrations.remote.as_ref();
        if remote.is_some_and(remote_notice::is_live) || self.page == Page::Settings {
            self.read_account(window, cx);
        }
    }

    /// "Sign out everywhere": asks first, ends open sessions as a leave does, then
    /// applies the server's new state the way a sign-out does.
    pub(super) fn sign_out_everywhere(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.integrations.remote_call.is_some() {
            return;
        }
        // The terminal and draft prompts take over from this dialog, which would cover them.
        self.settings.account.confirming_sign_out = false;
        cx.notify();
        if self.sessions_block_leave() {
            self.end_sessions(window, cx, Self::sign_out_everywhere);
            return;
        }
        if !self.can_leave(cx) {
            return;
        }
        self.settings.account.confirming_sign_out = true;
        let read = self.after_account_saves(|backend| backend.remote_sign_out_everywhere(), cx);
        self.settings.account.sign_out_error = None;
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.settings.integrations.remote_call = None;
                match result {
                    Ok(summary) => {
                        this.settings.account.confirming_sign_out = false;
                        this.apply_remote_summary(Some(summary), window, cx);
                    }
                    Err(error) => {
                        this.settings.account.confirming_sign_out = true;
                        this.settings.account.sign_out_error = Some(error.message);
                        // The server may have refused because this sign-in already ended.
                        this.refresh_remote_status(window, cx);
                    }
                }
                cx.notify();
            });
        });
        self.start_remote_call(task, cx);
    }

    /// Closes the open confirmation, unless a change is still running.
    pub(super) fn cancel_review(&mut self, cx: &mut Context<Self>) {
        if self.settings.account.change_call.is_some()
            || self.settings.integrations.remote_call.is_some()
        {
            return;
        }
        let state = &mut self.settings.account;
        state.confirming_sign_out = false;
        state.review = None;
        state.sign_out_error = None;
        state.change_error = None;
        cx.notify();
    }

    /// Runs the confirmed change: sign out everywhere, or the Users change under review.
    pub(super) fn confirm_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.account.confirming_sign_out {
            self.sign_out_everywhere(window, cx);
        } else {
            self.confirm_user_change(window, cx);
        }
    }

    /// The Account panel, `AccountPanel.svelte`.
    pub(super) fn account_settings_section(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.settings.account;
        let mut body = div().flex().flex_col().gap(px(16.)).w_full().min_w_0();
        if let Some(error) = &state.account_error {
            return body
                .child(labeled(
                    "account-error".into(),
                    error,
                    ui::sm(error.clone()).text_color(Tokens::destructive()),
                ))
                .child(
                    button(Variant::Outline, 24., false)
                        .id("settings-button:Try again")
                        .test_support()
                        .aria_label("Try again")
                        .child(ui::xs("Try again"))
                        .on_click(cx.listener(|this, _, window, cx| this.read_account(window, cx))),
                );
        }
        let Some(account) = state.account.as_ref() else {
            return body.child(labeled(
                "account-loading".into(),
                "Loading account…",
                ui::muted(ui::sm("Loading account…")),
            ));
        };
        let title = account_title(account);
        let description = route_text(account.route);
        let control = account.user.as_ref().map(|_| {
            button(Variant::Outline, 24., false)
                .id("settings-button:Sign out everywhere")
                .test_support()
                .aria_label("Sign out everywhere")
                .child(ui::xs("Sign out everywhere"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.settings.account.sign_out_error = None;
                    this.settings.account.confirming_sign_out = true;
                    cx.notify();
                }))
                .into_any_element()
        });
        body = body.child(account_header(&title, description, control));
        if account.has_visible_access == Some(false) {
            body = body.child(no_visible_access_surface("account-no-visible-access"));
        }
        let mut details = Details::new("account");
        if account.route != AccessRoute::Local {
            body = body.child(kubernetes_access(account, &mut details));
        }
        if let Some(user) = &account.user {
            body = body.child(
                card()
                    .child(labeled(
                        "account-identity-heading".into(),
                        "Identity",
                        ui::medium(ui::sm("Identity")),
                    ))
                    .child(identity_facts(
                        &mut details,
                        &user.user_name,
                        &user.issuer,
                        &user.subject,
                    )),
            );
        }
        if !account.sessions.is_empty() {
            let sessions = card().child(labeled(
                "account-sessions-heading".into(),
                "Active sessions",
                ui::medium(ui::sm("Active sessions")),
            ));
            let mut rows = div().flex().flex_col().gap(px(4.)).min_w_0();
            for (index, session) in account.sessions.iter().enumerate() {
                let who = if session.current {
                    "This session"
                } else {
                    "Another session"
                };
                let connection = if session.connected {
                    "Connected"
                } else {
                    "Disconnected"
                };
                let opened_at = self.exact_timestamp(&session.opened_at);
                let opened = format!("Opened {}", opened_at.unwrap_or(session.opened_at.clone()));
                rows = rows.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(labeled(
                            format!("account-session-{index}-who"),
                            who,
                            ui::sm(who),
                        ))
                        .child(labeled(
                            format!("account-session-{index}-state"),
                            connection,
                            ui::resource_fact(ui::Tone::Neutral, connection),
                        ))
                        .child(labeled(
                            format!("account-session-{index}-opened"),
                            &opened,
                            ui::muted(ui::sm(opened.clone())),
                        )),
                );
            }
            body = body.child(sessions.child(rows));
        }
        if account
            .user
            .as_ref()
            .is_some_and(|user| user.users_namespace.is_some())
        {
            body = body.child(self.users_panel(cx));
        }
        body
    }

    /// The confirmation over the workspace: "Sign out everywhere", or a Users change.
    pub(super) fn account_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = &self.settings.account;
        if state.confirming_sign_out {
            let review = ChangeReview {
                title: SIGN_OUT_EVERYWHERE_TITLE.to_owned(),
                message: SIGN_OUT_EVERYWHERE_MESSAGE,
                confirm: SIGN_OUT_EVERYWHERE_CONFIRM,
            };
            let pending = self.settings.integrations.remote_call.is_some();
            return Some(self.review_dialog(
                review,
                None,
                DialogState {
                    error: state.sign_out_error.clone(),
                    pending,
                    destructive: true,
                    blocked: false,
                },
                cx,
            ));
        }
        let review = state.review.as_ref()?;
        let pending = state.change_call.is_some();
        let groups = state.groups.read(cx).value().to_string();
        let groups_text =
            (review.kind == ChangeKind::SetGroups).then(|| self.groups_body(&groups, pending));
        let problem = (review.kind == ChangeKind::SetGroups)
            .then(|| groups_problem(&parse_groups(&groups)))
            .flatten();
        let destructive = matches!(
            review.kind,
            ChangeKind::Block | ChangeKind::SignOutEverywhere
        );
        let dialog = super::account_text::review_change(&review.label, review.kind, review.is_self);
        let scope = format!("User {} in namespace {}", review.name, review.namespace);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .min_w_0()
            .child(labeled(
                "account-review-scope".into(),
                &scope,
                ui::muted(ui::xs(scope.clone())),
            ))
            .children(groups_text);
        Some(self.review_dialog(
            dialog,
            Some(body.into_any_element()),
            DialogState {
                error: state.change_error.clone(),
                pending,
                destructive,
                blocked: problem.is_some(),
            },
            cx,
        ))
    }

    /// The "No visible access" notice shown above the workspace while the selected
    /// remote is live and the account can see nothing. Settings shows its own copy.
    pub(super) fn with_access_notice(
        &self,
        page: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = &self.settings.account;
        let live = self
            .settings
            .integrations
            .remote
            .as_ref()
            .is_some_and(remote_notice::is_live);
        let shown = live
            && !state.dismissed
            && self.page != Page::Settings
            && state
                .account
                .as_ref()
                .and_then(|account| account.has_visible_access)
                == Some(false);
        if !shown {
            return page;
        }
        let notice = div()
            .id("no-visible-access-notice")
            .test_support()
            .aria_label(NO_VISIBLE_ACCESS_TITLE)
            .flex()
            .items_start()
            .justify_between()
            .gap(px(12.))
            .px(px(16.))
            .py(px(12.))
            .border_b_1()
            .border_color(Tokens::border())
            .bg(Palette::amber500(0.1))
            .text_color(Palette::amber200())
            .text_sm()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .flex_1()
                    .min_w_0()
                    .child(labeled(
                        "no-visible-access-title".into(),
                        NO_VISIBLE_ACCESS_TITLE,
                        ui::medium(ui::sm(NO_VISIBLE_ACCESS_TITLE)),
                    ))
                    .child(labeled(
                        "no-visible-access-text".into(),
                        NO_VISIBLE_ACCESS,
                        ui::sm(NO_VISIBLE_ACCESS),
                    )),
            )
            .child(
                button(Variant::Outline, 24., false)
                    .id("settings-button:Dismiss")
                    .test_support()
                    .aria_label("Dismiss")
                    .child(ui::xs("Dismiss"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings.account.dismissed = true;
                        cx.notify();
                    })),
            );
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .size_full()
            .child(notice)
            .child(div().flex_1().min_h_0().min_w_0().child(page))
            .into_any_element()
    }

    /// The shared confirmation dialog, `ConfirmDialog.svelte`.
    fn review_dialog(
        &self,
        review: ChangeReview,
        body: Option<AnyElement>,
        state: DialogState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let DialogState {
            error,
            pending,
            destructive,
            blocked,
        } = state;
        let confirm = review.confirm;
        let title = review.title.clone();
        let cancel_disabled = pending;
        let confirm_disabled = pending || blocked;
        let mut card = ui::card()
            .id("account-dialog")
            .test_support()
            .role(gpui_kit::Role::Dialog)
            .aria_label(title.clone())
            .w(px(384.))
            .p(px(24.))
            .gap(px(16.))
            .flex()
            .flex_col()
            .min_w_0()
            .on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.cancel_review(cx);
                    cx.stop_propagation();
                }
            }))
            .child(labeled(
                "account-dialog-title".into(),
                &title,
                ui::heading(title.clone(), 18., 28.),
            ))
            .child(labeled(
                "account-dialog-message".into(),
                review.message,
                ui::muted(ui::sm(review.message)),
            ));
        if let Some(body) = body {
            card = card.child(body);
        }
        if let Some(error) = error {
            card = card.child(labeled(
                "account-dialog-error".into(),
                &error,
                ui::sm(error.clone()).text_color(Tokens::destructive()),
            ));
        }
        let mut confirm_button = button(
            if destructive {
                Variant::Destructive
            } else {
                Variant::Default
            },
            28.,
            confirm_disabled,
        )
        .id(format!("settings-button:{confirm}"))
        .test_support()
        .aria_label(confirm)
        .child(ui::xs(confirm));
        if !confirm_disabled {
            confirm_button = confirm_button
                .on_click(cx.listener(|this, _, window, cx| this.confirm_review(window, cx)));
        }
        let mut cancel_button = button(Variant::Outline, 28., cancel_disabled)
            .id("settings-button:Cancel")
            .test_support()
            .aria_label("Cancel")
            .child(ui::xs("Cancel"));
        if !cancel_disabled {
            cancel_button =
                cancel_button.on_click(cx.listener(|this, _, _, cx| this.cancel_review(cx)));
        }
        card = card.child(
            div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .child(cancel_button)
                .child(confirm_button),
        );
        div()
            .id("account-dialog-overlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui_kit::black().opacity(0.5))
            .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                cx.stop_propagation()
            })
            .child(card)
            .into_any_element()
    }

    /// The groups field of the Edit groups dialog, with the hint and any problem.
    fn groups_body(&self, groups: &str, pending: bool) -> Div {
        let problem = groups_problem(&parse_groups(groups));
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .min_w_0()
            .child(labeled(
                "kubecove-groups-label".into(),
                "KubeCove groups",
                ui::medium(ui::xs("KubeCove groups")),
            ))
            .child(
                div().id("kubecove-groups").test_support().child(
                    Textarea::new(&self.settings.account.groups)
                        .aria_label("KubeCove groups")
                        .disabled(pending)
                        .text_xs()
                        .h(px(80.)),
                ),
            )
            .child(labeled(
                "kubecove-groups-hint".into(),
                GROUPS_HINT,
                ui::muted(ui::xs(GROUPS_HINT)),
            ));
        if let Some(problem) = problem {
            body = body.child(labeled(
                "kubecove-groups-problem".into(),
                &problem,
                ui::xs(problem.clone()).text_color(Tokens::destructive()),
            ));
        }
        body
    }
}

/// The notice's surface on the Account panel.
fn no_visible_access_surface(id: &str) -> Observed {
    warning_surface()
        .id(gpui_kit::SharedString::from(id.to_owned()))
        .test_support()
        .aria_label(NO_VISIBLE_ACCESS_TITLE)
        .child(labeled(
            format!("{id}-title"),
            NO_VISIBLE_ACCESS_TITLE,
            ui::medium(ui::sm(NO_VISIBLE_ACCESS_TITLE)),
        ))
        .child(labeled(
            format!("{id}-text"),
            NO_VISIBLE_ACCESS,
            ui::sm(NO_VISIBLE_ACCESS),
        ))
}

/// A heading of the Kubernetes access card and the text under it.
fn access_group(id: &str, heading: &'static str) -> Div {
    div().flex().flex_col().gap(px(4.)).min_w_0().child(labeled(
        id.into(),
        heading,
        ui::medium(ui::sm(heading)),
    ))
}

/// The Kubernetes username, groups, ignored groups and deployment limits.
fn kubernetes_access(account: &MyAccount, details: &mut Details) -> Div {
    let username = access_group("account-username-heading", "Kubernetes username");
    let username = if let Some(error) = &account.identity_error {
        username.child(labeled(
            "account-identity-error".into(),
            error,
            ui::sm(error.clone()).text_color(Tokens::destructive()),
        ))
    } else {
        let shown = account.kubernetes_username.as_deref().unwrap_or("Unknown");
        username.child(labeled(
            "account-username".into(),
            shown,
            ui::xs(shown.to_owned())
                .line_height(px(20.))
                .font_family(MONO)
                .min_w_0(),
        ))
    };
    let groups = access_group("account-groups-heading", "Kubernetes groups");
    let groups = if account.kubernetes_groups.is_empty() {
        groups.child(labeled(
            "account-no-groups".into(),
            "None",
            ui::muted(ui::sm("None")),
        ))
    } else {
        let names = account.kubernetes_groups.iter().enumerate();
        groups.child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(4.))
                .min_w_0()
                .children(names.map(|(index, group)| {
                    let tooltip = group.clone();
                    labeled(
                        format!("account-group-{index}"),
                        group,
                        ui::truncated_mono_badge(group.clone()),
                    )
                    .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                })),
        )
    };
    let limits = account.read_only_cap.as_ref().map(|cap| {
        let text = read_only_text(cap);
        access_group("account-limits-heading", "Deployment limits").child(labeled(
            "account-limits".into(),
            &text,
            ui::muted(ui::sm(text.clone())),
        ))
    });
    let user = account.user.as_ref();
    card()
        .gap(px(12.))
        .child(username)
        .child(groups)
        .children(user.map_or_else(Vec::new, |user| ignored_groups(details, user)))
        .children(limits)
}
