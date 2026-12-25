//! Reviewed Helm release operations and chart sources (ADR 0050): the "Install chart" task of the
//! Helm page and the "Release operations" section of an open release.
//!
//! `inspector.rs` declares this file with `#[path]`, so `super` is `crate::inspector`. A module of
//! its own needs a path too: `#[path = "helm_operations/name.rs"] mod name;`.

#[path = "helm_operations/chart.rs"]
mod chart;
#[path = "helm_operations/chart_view.rs"]
mod chart_view;
#[path = "helm_operations/form.rs"]
mod form;
#[path = "helm_operations/host.rs"]
mod host;
#[path = "helm_operations/model.rs"]
mod model;
#[path = "helm_operations/parts.rs"]
mod parts;
#[path = "helm_operations/problems.rs"]
mod problems;
#[path = "helm_operations/release.rs"]
mod release;
#[path = "helm_operations/review_view.rs"]
mod review_view;
#[path = "helm_operations/run.rs"]
mod run;
#[path = "helm_operations/run_view.rs"]
mod run_view;
#[path = "helm_operations/task.rs"]
mod task;
#[path = "helm_operations/view.rs"]
mod view;

use super::{Inspector, Page, area};
use crate::targets::TestSupportExt;
use crate::ui;
use gpui_kit::{AnyElement, Context, Task, Window, prelude::*, px};

pub(super) struct HelmOperations {
    /// Whether the Helm page shows the install task instead of its releases.
    installing: bool,
    /// The context a chart is installed in.
    context: String,
    /// The install task. It outlives its page only while it runs.
    install: Option<host::Hosted>,
    /// The upgrade, rollback or uninstall in the dialog.
    dialog: Option<host::Hosted>,
    /// The state of the selected release.
    release: release::ReleaseState,
    /// The visit whose remote session was asked for a run that goes on.
    looked: Option<u64>,
    look: Option<Task<()>>,
}

impl HelmOperations {
    pub(super) fn new(_window: &mut Window, _cx: &mut Context<Inspector>) -> Self {
        Self {
            installing: false,
            context: String::new(),
            install: None,
            dialog: None,
            release: Default::default(),
            looked: None,
            look: None,
        }
    }

    pub(super) fn installing(&self) -> bool {
        self.installing
    }

    /// Runs when the Helm page closes.
    pub(super) fn cancel_reads(&mut self) {
        self.release.cancel();
    }

    /// Applies what a workspace, or a page the user returns to, had open.
    pub(super) fn restore(&mut self, installing: bool) {
        self.installing = installing;
    }
}

impl Inspector {
    /// Called by `sync_areas`: follows the scope while the install task shows.
    pub(super) fn sync_helm_operations(&mut self, _cx: &mut Context<Self>) {
        if self.page == Page::Helm && self.helm_operations.installing {
            self.helm_operations.context = self.scope.context.clone();
        }
    }

    pub(super) fn open_helm_install(&mut self, cx: &mut Context<Self>) {
        if self.page == Page::Helm && self.helm_operations.installing {
            return;
        }
        if !self.can_leave(cx) {
            self.defer_navigation(|this, _, cx| this.open_helm_install(cx), cx);
            return;
        }
        self.open_helm(cx);
        if self.page != Page::Helm {
            return;
        }
        self.helm_operations.installing = true;
        self.sync_areas(cx);
        cx.notify();
    }

    /// Shows the releases again. Every way to the release list comes through here.
    pub(super) fn close_helm_install(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.helm_operations.installing) {
            self.sync_areas(cx);
            cx.notify();
        }
    }

    /// The Helm page's header action.
    pub(super) fn helm_install_button(&self, cx: &mut Context<Self>) -> AnyElement {
        super::surface::small_button(Some("plus"), "Install chart")
            .id("helm-install-chart")
            .test_support()
            .aria_label("Install chart")
            .h(px(28.))
            .on_click(cx.listener(|this, _, _, cx| this.open_helm_install(cx)))
            .into_any_element()
    }

    pub(super) fn helm_install_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let context = self.helm_operations.context.clone();
        let body = match self.helm_install_view(window, cx) {
            Some(view) => ui::card().p(px(16.)).child(view).into_any_element(),
            None => area::empty(
                "helm-install-empty",
                "No context selected",
                "Choose a context to install a chart in.",
            ),
        };
        area::page(
            "package",
            "Install chart",
            context,
            vec![area::back(
                "Back to Helm",
                |this, cx| this.close_helm_install(cx),
                cx,
            )],
            body,
        )
    }
}
