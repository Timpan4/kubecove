//! The Administration page of the GitOps area (ADR 0054): the failures several deliveries share,
//! then the administration of Argo CD and Flux for users who may see it.
//!
//! `inspector.rs` declares this file with `#[path]`, so `super` is `crate::inspector`.
//! The changes live in `writes.rs` and below it. The inventory does not depend on them.

#[path = "gitops_admin/export.rs"]
mod export;
#[path = "gitops_admin/failures.rs"]
mod failures;
#[path = "gitops_admin/inventory.rs"]
mod inventory;
#[path = "gitops_admin/model.rs"]
mod model;
#[path = "gitops_admin/notes.rs"]
mod notes;
#[path = "gitops_admin/writes.rs"]
mod writes;

use super::controls::{Variant, button};
use super::friendly_error::Operation;
use super::{Inspector, Page, area, request::Query};
use crate::backend::{Backend, Read};
use crate::gitops_surface::Focus;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{AnyElement, Context, Div, Role, SharedString, Window, div, prelude::*, px};
use kubecove_lib::models::{ArgoAdminInventory, FluxAdminInventory, GitOpsSharedFailures};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// The age at which the reads run again when the page opens, as for the controller panels.
const STALE: Duration = Duration::from_secs(60);

pub(super) struct GitopsAdmin {
    /// The context and workspace namespaces everything below belongs to.
    scope: Option<(String, Vec<String>)>,
    failures: Query<GitOpsSharedFailures>,
    argo: Query<ArgoAdminInventory>,
    flux: Query<FluxAdminInventory>,
    /// When the shown reads started. `None` reads again.
    read_at: Option<Instant>,
    /// The causes whose affected objects show, by group ID.
    open: BTreeSet<String>,
    export: export::Export,
    writes: writes::Writes,
}

impl GitopsAdmin {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Inspector>) -> Self {
        Self {
            scope: None,
            failures: Query::default(),
            argo: Query::default(),
            flux: Query::default(),
            read_at: None,
            open: BTreeSet::new(),
            export: export::Export::new(window, cx),
            writes: Default::default(),
        }
    }

    /// Drops everything read: a changed kubeconfig source can give a context name another cluster.
    pub(super) fn forget(&mut self) {
        self.scope = None;
        self.failures = Query::default();
        self.argo = Query::default();
        self.flux = Query::default();
        self.read_at = None;
        self.open.clear();
        self.export.clear();
        self.close_form();
    }

    /// Drops the form and the Secret names it read.
    pub(super) fn close_form(&mut self) {
        self.writes = Default::default();
    }

    /// Leaving the page cancels its reads. They start again on return.
    fn leave(&mut self) {
        if self.fetching() {
            self.failures.cancel();
            self.argo.cancel();
            self.flux.cancel();
            self.read_at = None;
        }
        self.export.cancel();
        self.close_form();
    }

    fn fetching(&self) -> bool {
        self.failures.fetching() || self.argo.fetching() || self.flux.fetching()
    }

    fn failed(&self) -> bool {
        self.failures.failure().is_some()
            || self.failures.refresh_error().is_some()
            || self.argo.failure().is_some()
            || self.argo.refresh_error().is_some()
            || self.flux.failure().is_some()
            || self.flux.refresh_error().is_some()
    }
}

/// One line of text that assistive technology and the parity driver read.
fn line(id: impl Into<SharedString>, content: String) -> AnyElement {
    ui::muted(ui::xs(content.clone()))
        .min_w_0()
        .id(id.into())
        .test_support()
        .aria_label(content)
        .into_any_element()
}

/// The frame of one named region of the page.
fn region(id: String, title: String) -> gpui_kit::Stateful<Div> {
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .min_w_0()
        .px(px(12.))
        .py(px(10.))
        .rounded(px(10.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::card())
        .shadow_sm()
        .child(ui::heading(title, 14., 20.))
        .id(SharedString::from(id))
}

impl Inspector {
    /// Called by `sync_areas`: reads for the scope while the page shows, and stops when it does not.
    pub(super) fn sync_gitops_admin(&mut self, cx: &mut Context<Self>) {
        if self.page != Page::GitOps || self.gitops_page.focus != Focus::Administration {
            self.gitops_admin.leave();
            return;
        }
        let context = self.scope.context.clone();
        if context.is_empty() {
            return;
        }
        let namespaces = self
            .scope_workspace()
            .map_or_default(|workspace| workspace.namespaces.clone());
        let scope = Some((context, namespaces));
        let state = &mut self.gitops_admin;
        if state.scope != scope {
            state.forget();
            state.scope = scope;
        }
        let fresh = state.read_at.is_some_and(|read| read.elapsed() < STALE);
        if state.fetching() || (fresh && !state.failed()) {
            return;
        }
        self.reread_gitops_admin(cx);
    }

    /// Reads the failures and both inventories again. What shows stays until they answer.
    pub(super) fn reread_gitops_admin(&mut self, cx: &mut Context<Self>) {
        if self.gitops_admin.scope.is_none() {
            return;
        }
        self.gitops_admin.read_at = Some(Instant::now());
        self.read_gitops_admin(
            "get_gitops_shared_failures",
            |backend, context, namespaces| backend.gitops_shared_failures(context, namespaces),
            |state| &mut state.failures,
            cx,
        );
        self.read_gitops_admin(
            "get_argo_admin_inventory",
            |backend, context, namespaces| backend.argo_admin_inventory(context, namespaces),
            |state| &mut state.argo,
            cx,
        );
        self.read_gitops_admin(
            "get_flux_admin_inventory",
            |backend, context, namespaces| backend.flux_admin_inventory(context, namespaces),
            |state| &mut state.flux,
            cx,
        );
        cx.notify();
    }

    fn read_gitops_admin<T: Send + 'static>(
        &mut self,
        command: &'static str,
        read: fn(&dyn Backend, String, Vec<String>) -> Read<T>,
        query: fn(&mut GitopsAdmin) -> &mut Query<T>,
        cx: &mut Context<Self>,
    ) {
        let Some((context, namespaces)) = self.gitops_admin.scope.clone() else {
            return;
        };
        let backend = self.backend.clone();
        let read = self.timings.measure(
            command,
            crate::read_retry::read(cx.background_executor().clone(), move || {
                read(backend.as_ref(), context.clone(), namespaces.clone())
            }),
        );
        // The query owns the task, so another scope drops this read before it settles.
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                query(&mut this.gitops_admin).settle(result);
                cx.notify();
            });
        });
        query(&mut self.gitops_admin).start(task);
    }

    pub(super) fn gitops_admin_page(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let context = self.scope.context.clone();
        let icon = if self.gitops_admin.fetching() {
            ui::spinner(12., Tokens::foreground()).into_any_element()
        } else {
            ui::icon("refresh-cw", 12., Tokens::foreground()).into_any_element()
        };
        let refresh = button(Variant::Outline, 24., false)
            .child(icon)
            .child("Refresh administration")
            .id("gitops-admin-refresh")
            .test_support()
            .role(Role::Button)
            .aria_label("Refresh administration")
            .on_click(cx.listener(|this, _, _, cx| this.reread_gitops_admin(cx)))
            .into_any_element();
        let back = area::back("Back to GitOps", Self::leave_gitops_page, cx);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .children(self.shared_failures_view(cx))
            .children(self.argo_admin_view(cx))
            .children(self.flux_admin_view(cx));
        area::page(
            "wrench",
            "Administration",
            context,
            vec![refresh, back],
            body,
        )
    }

    /// The loading line or the failure of one read, and whether its data may show.
    fn admin_read_state<T>(
        &self,
        query: &Query<T>,
        key: &'static str,
        loading: &'static str,
        (failed, stale): (&'static str, &'static str),
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, bool) {
        let phase = self.loading.phase(key, query.pending());
        if phase.shown() {
            return (Some(line(key, loading.to_owned())), false);
        }
        if !phase.ready() {
            return (None, false);
        }
        let status = if let Some(error) = query.failure() {
            Some(self.page_read_failure(failed, error, Operation::Resources, cx))
        } else {
            query
                .refresh_error()
                .map(|error| self.partial_read_failure(stale, error, Operation::Resources, cx))
        };
        (status, true)
    }
}
