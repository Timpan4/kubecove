//! Keeps the signed-in person's workspaces on the selected server (ADR 0056), as
//! `accountWorkspaces.ts` does for the web. The launcher and the remote host's in-memory
//! preferences hold the copy that is shown. This desktop's own workspaces never take part.

use super::Inspector;
use super::controls::{Variant, button};
use super::request::InFlight;
use crate::backend::{Backend, Read};
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use crate::workspaces::account::{self, Link, Sent};
use gpui_kit::{Context, Div, Window, div, prelude::*, px};
use kubecove_lib::models::{AppErrorKind, MyWorkspaceSaved, MyWorkspaces};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

/// Joins changes that follow each other, such as a pin and the visit it causes.
const SAVE_DELAY: Duration = Duration::from_millis(400);
const RETRY_DELAY: Duration = Duration::from_secs(10);
/// A server that does not answer must not hold up a disconnect.
const LEAVE_LIMIT: Duration = Duration::from_secs(5);
const DELETED: &str = "This workspace was deleted in another tab or device. You can finish here, but changes are no longer saved.";
const UNSAVED: &str = "Workspace changes are not saved to your account yet. KubeCove keeps trying.";

#[derive(Default)]
pub(super) struct AccountWorkspaces {
    /// Whether the server keeps this person's workspaces.
    on: bool,
    /// The server's kubeconfig source, under which port forwards are filed.
    source: String,
    links: BTreeMap<u64, Link>,
    /// Deleted here, and not yet on the server.
    deleted: BTreeSet<String>,
    /// Workspaces in memory from before this session. They may be another person's.
    before: Option<BTreeSet<u64>>,
    /// The open workspace that was deleted elsewhere. It goes when it closes.
    orphan: Option<u64>,
    /// The account's workspace that was open when the runtime was reset.
    reopen: Option<String>,
    load_error: Option<String>,
    unsaved: Option<String>,
    load: Option<InFlight>,
    save: Option<InFlight>,
    /// Only a delay can be skipped. An in-flight save or delete must finish in order.
    waiting_for_delay: bool,
    closing: bool,
    close_after_save: Option<tokio::sync::oneshot::Sender<bool>>,
    /// The change that the server has not answered yet.
    sending: Option<(u64, Sent)>,
    /// Workspaces that already failed in this round of saves.
    failed: BTreeSet<String>,
    /// Counts finished saves, so a list that was read before one is not applied after it.
    saves: u64,
}

impl AccountWorkspaces {
    pub(super) fn is_on(&self) -> bool {
        self.on
    }

    /// Whether the store can hold a person's workspaces. While the list is read, and after
    /// that failed, what they made is in the same store.
    pub(super) fn may_hold_personal(&self) -> bool {
        self.on || self.load.is_some() || self.load_error.is_some()
    }
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

enum Change {
    Save(u64, Box<Sent>),
    Delete(String),
}

impl Inspector {
    /// Drops the person's workspaces before the runtime is reset. The next person on the same
    /// server must neither see nor receive them.
    pub(super) fn forget_account_workspaces(&mut self) {
        let account = std::mem::take(&mut self.account_workspaces);
        let personal = account.may_hold_personal();
        self.account_workspaces.reopen = self
            .launcher
            .active
            .and_then(|id| account.links.get(&id))
            .map(|link| link.account_id.clone())
            // A second reset finds no links, and must not lose the open workspace.
            .or(account.reopen);
        if !personal {
            return;
        }
        // The next load reads this store again. After a disconnect the selected store is this
        // computer's own, so the backend must name the one to clear.
        if let Err(error) = self.backend.forget_remote_workspaces() {
            self.persistence_error = Some(error.message);
        }
    }

    /// Reads the account's workspaces if a signed-in server is selected.
    pub(super) fn load_account_workspaces(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.remote_has_session() || self.account_workspaces.load.is_some() {
            return;
        }
        // A failed read is tried again. Workspaces made since then are this person's.
        if !self.account_workspaces.on && self.account_workspaces.before.is_none() {
            self.account_workspaces.before =
                Some(self.launcher.saved.iter().map(|saved| saved.id).collect());
        }
        self.account_workspaces.load_error = None;
        let saves = self.account_workspaces.saves;
        let read = self.backend.my_workspaces();
        // Port forwards are filed under the source, so it must be known first.
        let source = self.backend.kubeconfig_sources();
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let source = source.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.account_workspaces.load = None;
                match (result, source) {
                    (
                        Ok(MyWorkspaces {
                            available: false, ..
                        }),
                        _,
                    ) => {}
                    (Ok(read), Ok(source)) => {
                        this.account_workspaces.source = source.source_key;
                        if saves == this.account_workspaces.saves
                            && this.account_workspaces.save.is_none()
                        {
                            this.show_account_workspaces(read, window, cx);
                        }
                    }
                    (Err(error), _) | (_, Err(error)) => {
                        // An open account keeps what it shows.
                        if !this.account_workspaces.on {
                            this.account_workspaces.load_error = Some(error.message);
                        }
                    }
                }
                cx.notify();
            });
        });
        self.account_workspaces.load = Some(task.into());
        cx.notify();
    }

    /// Shows what the server keeps. Unsaved changes here stay and are merged when they are saved.
    fn show_account_workspaces(
        &mut self,
        read: MyWorkspaces,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut document = self.persisted.clone();
        let source = self.account_workspaces.source.clone();
        let first = !std::mem::replace(&mut self.account_workspaces.on, true);
        if first {
            for id in self.account_workspaces.before.take().unwrap_or_default() {
                account::forget(&mut document, id, &source);
            }
        }
        self.link_new_workspaces();
        let time = now();
        let account = &mut self.account_workspaces;
        let clean = account
            .links
            .iter()
            .filter(|(id, link)| {
                link.is_stored()
                    && link
                        .unsaved(None, &document, **id, &source, &time)
                        .is_empty()
            })
            .map(|(id, _)| *id)
            .collect::<BTreeSet<_>>();
        let mut stored = read.workspaces;
        // The launcher lists the latest edit first.
        stored.sort_by(|left, right| {
            left.document["updatedAt"]
                .as_str()
                .cmp(&right.document["updatedAt"].as_str())
        });
        let kept = stored
            .iter()
            .map(|workspace| workspace.id.clone())
            .collect::<BTreeSet<_>>();
        for workspace in stored {
            if account.deleted.contains(&workspace.id) {
                continue;
            }
            let known = account
                .links
                .iter()
                .find(|(_, link)| link.account_id == workspace.id)
                .map(|(id, _)| *id);
            let id = known.unwrap_or(self.launcher.next);
            if known.is_some()
                && (!clean.contains(&id)
                    || account.links[&id].holds(&workspace.document)
                    // The page must not move to another cluster while someone works in it.
                    || (self.launcher.active == Some(id)
                        && account.links[&id].moves(&workspace.document)))
            {
                continue;
            }
            let order = self.launcher.next;
            self.launcher.next = order.saturating_add(1);
            if !account::adopt(&mut document, id, order, &workspace.document, &source) {
                continue;
            }
            account
                .links
                .entry(id)
                .or_insert_with(|| Link::new(workspace.id, time.clone()))
                .settle(workspace.document, &document, id, &source);
        }
        let gone = clean
            .iter()
            .copied()
            .filter(|id| !kept.contains(&account.links[id].account_id))
            .collect::<Vec<_>>();
        for id in gone {
            self.account_workspace_deleted(&mut document, id);
        }
        // Workspaces with one name share their port forwards, so another one's may have changed.
        for id in clean {
            if let Some(link) = self.account_workspaces.links.get_mut(&id) {
                link.rebase(&document, id, &source);
            }
        }
        self.show_account_document(document, cx);
        let reopen = self
            .account_workspaces
            .reopen
            .take()
            .and_then(|account_id| {
                self.account_workspaces
                    .links
                    .iter()
                    .find(|(_, link)| link.account_id == account_id)
                    .map(|(id, _)| *id)
            });
        // The same person signed in again, and has not opened anything else.
        if reopen.is_some() && !self.workspace_open() {
            self.relink_active_workspace(reopen);
            self.workspace_name = self.open_workspace_name();
            self.load_contexts(window, cx);
        }
    }

    fn open_workspace_name(&self) -> gpui_kit::SharedString {
        self.launcher
            .saved
            .iter()
            .find(|saved| Some(saved.id) == self.launcher.active)
            .map_or_else(
                || self.workspace_name.clone(),
                |saved| saved.name.clone().into(),
            )
    }

    /// Replaces the shown workspaces with `document`'s.
    fn show_account_document(
        &mut self,
        document: crate::preferences::Document,
        cx: &mut Context<Self>,
    ) {
        self.launcher.saved.clone_from(&document.workspaces);
        self.launcher.transfer.documents =
            document.workspace_documents.clone().into_iter().collect();
        self.persisted = document;
        match self
            .launcher
            .saved
            .iter()
            .find(|saved| Some(saved.id) == self.launcher.active)
        {
            Some(open) => self.rbac.reviews = open.reviews.clone(),
            None if self.launcher.active.is_some() => {
                self.launcher.active = None;
                self.launcher.context_override = None;
                self.launcher.open = self.page != super::Page::Settings;
            }
            None => {}
        }
        self.workspace_name = self.open_workspace_name();
        if self
            .launcher
            .editing
            .is_some_and(|id| !self.launcher.saved.iter().any(|saved| saved.id == id))
        {
            self.launcher.editing = None;
        }
        self.update_saved_overview();
        self.save_preferences(cx);
    }

    /// Another client deleted a workspace. The open one stays until it closes.
    fn account_workspace_deleted(&mut self, document: &mut crate::preferences::Document, id: u64) {
        self.account_workspaces.links.remove(&id);
        if self.launcher.active == Some(id) {
            self.account_workspaces.orphan = Some(id);
            self.notice = Some(DELETED.into());
        } else {
            account::forget(document, id, &self.account_workspaces.source);
        }
    }

    /// Drops a workspace that was deleted elsewhere once it is no longer open.
    pub(super) fn drop_orphaned_workspace(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.account_workspaces.orphan else {
            return;
        };
        if self.launcher.active == Some(id) {
            return;
        }
        self.account_workspaces.orphan = None;
        let mut document = self.persisted.clone();
        account::forget(&mut document, id, &self.account_workspaces.source);
        self.show_account_document(document, cx);
    }

    /// Gives every workspace that started here an ID in the account.
    fn link_new_workspaces(&mut self) {
        let account = &mut self.account_workspaces;
        for saved in &self.persisted.workspaces {
            if account.orphan != Some(saved.id) {
                account
                    .links
                    .entry(saved.id)
                    .or_insert_with(|| Link::new(uuid::Uuid::new_v4().to_string(), now()));
            }
        }
    }

    fn next_account_change(&self) -> Option<Change> {
        let account = &self.account_workspaces;
        let time = now();
        if let Some(id) = account
            .deleted
            .iter()
            .find(|id| !account.failed.contains(*id))
        {
            return Some(Change::Delete(id.clone()));
        }
        account.links.iter().find_map(|(id, link)| {
            if account.failed.contains(&link.account_id) {
                return None;
            }
            link.unsaved(None, &self.persisted, *id, &account.source, &time)
                .into_iter()
                .next()
                .map(|sent| Change::Save(*id, Box::new(sent)))
        })
    }

    /// Runs after every change to the saved workspaces.
    pub(super) fn queue_account_save(&mut self, cx: &mut Context<Self>) {
        if !self.account_workspaces.on {
            return;
        }
        self.link_new_workspaces();
        let saved = &self.persisted.workspaces;
        let account = &mut self.account_workspaces;
        account.links.retain(|id, link| {
            let kept = saved.iter().any(|saved| saved.id == *id);
            if !kept {
                account.deleted.insert(link.account_id.clone());
            }
            kept
        });
        if account.save.is_none() && self.next_account_change().is_some() {
            self.save_account_after(SAVE_DELAY, cx);
        }
    }

    fn save_account_after(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.account_workspaces.waiting_for_delay = true;
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| this.save_account_now(cx));
        });
        self.account_workspaces.save = Some(task.into());
    }

    fn save_account_now(&mut self, cx: &mut Context<Self>) {
        self.account_workspaces.waiting_for_delay = false;
        self.account_workspaces.failed.clear();
        self.save_next_account_change(cx);
    }

    fn save_next_account_change(&mut self, cx: &mut Context<Self>) {
        self.account_workspaces.sending = None;
        // The next session may be another person's.
        if !self.remote_has_session() {
            self.account_workspaces.save = None;
            self.account_workspaces.closing = false;
            self.account_workspaces.close_after_save = None;
            return;
        }
        let Some(change) = self.next_account_change() else {
            self.account_workspaces.save = None;
            if let Some(done) = self.account_workspaces.close_after_save.take() {
                let _ = done.send(self.account_workspaces.failed.is_empty());
            }
            if self.account_workspaces.failed.is_empty() {
                self.account_workspaces.unsaved = None;
            } else {
                self.save_account_after(RETRY_DELAY, cx);
            }
            cx.notify();
            return;
        };
        let task = match change {
            Change::Delete(id) => {
                let read = self.backend.delete_my_workspace(id.clone());
                cx.spawn(async move |this, cx| {
                    let result = read.await;
                    let _ = this.update(cx, |this, cx| {
                        match result {
                            Ok(()) => {
                                this.account_workspaces.deleted.remove(&id);
                            }
                            Err(error) => this.account_save_failed(id, error.message),
                        }
                        this.account_workspaces.saves += 1;
                        this.save_next_account_change(cx);
                    });
                })
            }
            Change::Save(id, sent) => {
                self.account_workspaces.sending = Some((id, (*sent).clone()));
                let read = self.backend.save_my_workspace(sent.update.clone());
                cx.spawn(async move |this, cx| {
                    let result = read.await;
                    let _ = this.update(cx, |this, cx| {
                        match result {
                            Ok(saved) => this.account_saved(id, &sent, saved, cx),
                            Err(error) => {
                                // A refused change was not saved. Any other failure may hide that it was.
                                if let Some(link) = this.account_workspaces.links.get_mut(&id) {
                                    link.unanswered = (error.kind != AppErrorKind::Validation)
                                        .then(|| (*sent).clone());
                                }
                                this.account_save_failed(sent.update.id, error.message);
                            }
                        }
                        this.account_workspaces.saves += 1;
                        this.save_next_account_change(cx);
                    });
                })
            }
        };
        self.account_workspaces.save = Some(task.into());
    }

    /// Keep the window alive while the normal save queue drains. Switching
    /// accounts drops the sender and cancels this close request.
    pub(super) fn can_close_after_account_saves(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.account_workspaces.closing {
            return false;
        }
        if self.account_workspaces.save.is_none() || !self.remote_has_session() {
            return true;
        }
        let (done, saved) = tokio::sync::oneshot::channel();
        self.account_workspaces.closing = true;
        self.account_workspaces.close_after_save = Some(done);
        if self.account_workspaces.waiting_for_delay {
            self.save_account_now(cx);
        }
        let limit = cx.background_executor().timer(LEAVE_LIMIT);
        cx.spawn_in(window, async move |this, cx| {
            use futures_util::future::{Either, select};
            let close = match select(saved, Box::pin(limit)).await {
                Either::Left((Err(_), _)) => return,
                Either::Left((Ok(true), _)) => true,
                Either::Left((Ok(false), _)) | Either::Right(_) => matches!(
                    cx.prompt(
                        gpui_kit::PromptLevel::Warning,
                        "Workspace changes may not be saved",
                        Some("Keep KubeCove open to continue saving. Closing now may lose your changes."),
                        &["Keep open", "Close anyway"],
                    ).await,
                    Ok(1)
                ),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.account_workspaces.closing {
                    return;
                }
                this.account_workspaces.closing = false;
                this.account_workspaces.close_after_save = None;
                if close && this.can_leave(cx) {
                    window.remove_window();
                }
            });
        })
        .detach();
        false
    }

    /// Runs `call`, which ends this session, after the changes that still wait are saved.
    pub(super) fn after_account_saves<T: Send + 'static>(
        &self,
        call: impl FnOnce(&dyn Backend) -> Read<T> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Read<T> {
        let account = &self.account_workspaces;
        let mut changes = Vec::new();
        if account.on && self.remote_has_session() {
            let time = now();
            // A save without an answer goes again and first. The changes after it start from there,
            // and a workspace that was deleted meanwhile must not be created after its deletion.
            let sending = account.sending.as_ref();
            changes.extend(sending.map(|(id, sent)| Change::Save(*id, Box::new(sent.clone()))));
            changes.extend(account.deleted.iter().cloned().map(Change::Delete));
            changes.extend(account.links.iter().flat_map(|(id, link)| {
                let sending = sending.filter(|(sending, _)| sending == id);
                link.unsaved(
                    sending.map(|(_, sent)| sent),
                    &self.persisted,
                    *id,
                    &account.source,
                    &time,
                )
                .into_iter()
                .map(|sent| Change::Save(*id, Box::new(sent)))
            }));
        }
        if changes.is_empty() {
            return call(self.backend.as_ref());
        }
        let backend = self.backend.clone();
        let limit = cx.background_executor().timer(LEAVE_LIMIT);
        Box::pin(async move {
            let saves = async {
                for change in changes {
                    // The session is ending, so there is nowhere to report a failure or retry.
                    let _ = match change {
                        Change::Delete(id) => backend.delete_my_workspace(id).await,
                        Change::Save(_, sent) => {
                            backend.save_my_workspace(sent.update).await.map(|_| ())
                        }
                    };
                }
            };
            let _ = futures_util::future::select(Box::pin(saves), Box::pin(limit)).await;
            call(backend.as_ref()).await
        })
    }

    fn account_save_failed(&mut self, id: String, message: String) {
        if self.account_workspaces.unsaved.is_none() {
            self.notice = Some(UNSAVED.into());
        }
        self.account_workspaces.unsaved = Some(message);
        self.account_workspaces.failed.insert(id);
    }

    fn account_saved(
        &mut self,
        id: u64,
        sent: &Sent,
        saved: MyWorkspaceSaved,
        cx: &mut Context<Self>,
    ) {
        let source = self.account_workspaces.source.clone();
        let mut document = self.persisted.clone();
        let Some(link) = self.account_workspaces.links.get_mut(&id) else {
            // Deleted here while it was being saved. The deletion follows.
            return;
        };
        link.unanswered = None;
        // Keep the window open to show the server's conflict or deletion
        // notice. Neither outcome is a successful save of the local edit.
        if !matches!(saved, MyWorkspaceSaved::Saved { .. }) {
            self.account_workspaces.close_after_save = None;
            self.account_workspaces.closing = false;
        }
        let order = document
            .workspaces
            .iter()
            .find(|saved| saved.id == id)
            .map_or(id, |saved| saved.updated);
        match saved {
            MyWorkspaceSaved::Saved { document: stored } => {
                let moves = link.sends_other_scope(sent, &stored);
                if !link.still_shows(sent, &document, id, &source)
                    || (moves && self.launcher.active == Some(id))
                    || !account::adopt(&mut document, id, order, &stored, &source)
                {
                    link.sent(sent);
                    return;
                }
                link.settle(stored, &document, id, &source);
                if link.still_shows(sent, &document, id, &source) {
                    return;
                }
            }
            MyWorkspaceSaved::Conflict { document: stored } => {
                let name = sent.update.document["name"].as_str().unwrap_or_default();
                self.notice = Some(format!(
                    "Your last change to {name} was not saved, because the same part was changed in another tab or on another device. This is the version from there."
                ));
                if account::adopt(&mut document, id, order, &stored, &source) {
                    link.settle(stored, &document, id, &source);
                } else {
                    account::forget(&mut document, id, &source);
                    self.account_workspaces.links.remove(&id);
                }
            }
            MyWorkspaceSaved::Deleted => self.account_workspace_deleted(&mut document, id),
        }
        self.show_account_document(document, cx);
    }

    pub(super) fn account_workspaces_notice(&self, cx: &mut Context<Self>) -> Option<Div> {
        let account = &self.account_workspaces;
        let panel = div().flex().flex_col().items_start().gap(px(8.));
        let line = |text: String| {
            ui::muted(ui::xs(text.clone()))
                .id(gpui_kit::SharedString::from(format!(
                    "account-workspaces:{text}"
                )))
                .test_support()
                .aria_label(text)
        };
        let action = |label: &'static str| {
            button(Variant::Outline, 28., false)
                .id(gpui_kit::SharedString::from(format!(
                    "settings-button:{label}"
                )))
                .test_support()
                .aria_label(label)
                .child(label)
        };
        if let Some(error) = &account.load_error {
            return Some(
                panel
                    .child(ui::medium(ui::sm(
                        "Your saved workspaces could not be loaded",
                    )))
                    .child(line(error.clone()))
                    .child(line(
                        "Until they load, new workspaces last until KubeCove closes.".into(),
                    ))
                    .child(action("Load again").on_click(
                        cx.listener(|this, _, window, cx| this.load_account_workspaces(window, cx)),
                    )),
            );
        }
        if !account.on {
            return None;
        }
        let mut panel = panel.child(line(
            "Workspaces are saved to your account on this server.".into(),
        ));
        if let Some(reason) = &account.unsaved {
            panel = panel
                .child(
                    ui::medium(ui::sm("Workspace changes are not saved yet"))
                        .text_color(Tokens::destructive()),
                )
                .child(line(reason.clone()))
                .child(action("Save again").on_click(cx.listener(|this, _, _, cx| {
                    this.save_account_now(cx);
                })));
        }
        Some(panel)
    }
}
