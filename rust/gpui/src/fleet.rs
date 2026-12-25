//! The Fleet page: versions, health, certificates and API compatibility of the workspace's contexts
//! (ADR 0055).
//!
//! Every context has its own read and shows as soon as it answers. Leaving the page drops the
//! reads, which cancels them, and the consent to read TLS Secrets. The page selects nothing and
//! operates on nothing: each row opens one object in the context it was read from.
//!
//! `inspector.rs` declares this file with `#[path]`, so `super` is `crate::inspector`, and the
//! modules here need a path too.

#[path = "fleet/api_model.rs"]
mod api_model;
#[path = "fleet/apis.rs"]
mod apis;
#[path = "fleet/contexts.rs"]
mod contexts;
#[path = "fleet/dialogs.rs"]
mod dialogs;
#[path = "fleet/model.rs"]
mod model;
#[path = "fleet/objects.rs"]
mod objects;
#[path = "fleet/parts.rs"]
mod parts;
#[path = "fleet/pickers.rs"]
mod pickers;
#[path = "fleet/rows.rs"]
mod rows;

use super::{Inspector, Page, area};
use dialogs::Dialogs;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{AnyElement, AppContext, Context, Entity, Subscription, Window, prelude::*};
use kubecove_lib::models::{FleetApiReport, FleetContextReport};
use model::{Grouping, Slot, plural};
use pickers::Pickers;
use std::collections::BTreeSet;

/// How many rows a list shows, and how many its button adds.
const ROWS: usize = 100;

/// What the reads belong to. Another scope starts the page over.
#[derive(PartialEq, Eq)]
struct Scope {
    workspace: Option<u64>,
    /// Changes when another kubeconfig source is saved.
    source: u64,
    contexts: Vec<String>,
    namespaces: Vec<String>,
}

struct ApiCheck {
    /// `None` asks for the minor version after each context's own.
    target: Option<String>,
    contexts: Vec<Slot<FleetApiReport>>,
}

pub(super) struct Fleet {
    scope: Option<Scope>,
    /// The workspace's contexts, in its order.
    contexts: Vec<Slot<FleetContextReport>>,
    /// The contexts whose TLS Secrets the user asked for. Never stored.
    tls_contexts: BTreeSet<String>,
    /// `None` until the user asks for a check.
    apis: Option<ApiCheck>,
    grouping: Grouping,
    /// The key of the one group to show.
    shown_group: Option<String>,
    /// The context the user compares the others with.
    baseline: Option<String>,
    findings: usize,
    certificates: usize,
    pickers: Pickers,
    dialogs: Dialogs,
    target_version: Entity<InputState>,
    _on_target_version: Subscription,
}

impl Fleet {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Inspector>) -> Self {
        let target_version = cx.new(|cx| InputState::new(window, cx).placeholder("Next version"));
        let on_target_version =
            cx.subscribe_in(&target_version, window, |this, _, event, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.check_fleet_apis(cx);
                }
            });
        Self {
            scope: None,
            contexts: Vec::new(),
            tls_contexts: BTreeSet::new(),
            apis: None,
            grouping: Grouping::None,
            shown_group: None,
            baseline: None,
            findings: ROWS,
            certificates: ROWS,
            pickers: Pickers::new(window, cx),
            dialogs: Dialogs::new(window, cx),
            target_version,
            _on_target_version: on_target_version,
        }
    }

    /// Cancels the reads and forgets what was read, chosen and confirmed.
    pub(super) fn close(&mut self) {
        self.scope = None;
        self.contexts.clear();
        self.tls_contexts.clear();
        self.apis = None;
        self.grouping = Grouping::None;
        self.shown_group = None;
        self.baseline = None;
        self.findings = ROWS;
        self.certificates = ROWS;
        self.dialogs.forget();
    }

    fn report(&self, context: &str) -> Option<&FleetContextReport> {
        self.contexts
            .iter()
            .find(|slot| slot.context == context)?
            .report()
    }
}

impl Inspector {
    /// Called by `sync_areas`: reads the scope while the page shows, and drops the reads when it
    /// does not.
    pub(super) fn sync_fleet(&mut self, cx: &mut Context<Self>) {
        if self.page != Page::Fleet {
            self.fleet.close();
            return;
        }
        if self.follow_fleet_scope(cx) {
            return;
        }
        self.refresh_fleet(cx);
    }

    /// Starts over when the workspace or the kubeconfig source changed. Returns whether it did.
    fn follow_fleet_scope(&mut self, cx: &mut Context<Self>) -> bool {
        let mut contexts = self.workspace_contexts();
        contexts.retain(|context| !context.is_empty());
        let scope = Scope {
            workspace: self.launcher.active,
            source: self.launcher.kubeconfig.generation(),
            contexts,
            namespaces: self.workspace_namespaces(),
        };
        if self.fleet.scope.as_ref() == Some(&scope) {
            return false;
        }
        self.fleet.close();
        self.fleet.contexts = scope.contexts.iter().cloned().map(Slot::new).collect();
        self.fleet.scope = Some(scope);
        for index in 0..self.fleet.contexts.len() {
            self.read_fleet_context(index, cx);
        }
        true
    }

    fn read_fleet_context(&mut self, index: usize, cx: &mut Context<Self>) {
        let context = self.fleet.contexts[index].context.clone();
        let include_tls_secrets = self.fleet.tls_contexts.contains(&context);
        let read = self.timings.measure(
            "get_fleet_context",
            self.backend.fleet_context(
                context.clone(),
                self.workspace_namespaces(),
                include_tls_secrets,
            ),
        );
        let task = cx.spawn(async move |this, cx| {
            let answer = read.await;
            let _ = this.update(cx, |this, cx| {
                let mut slots = this.fleet.contexts.iter_mut();
                if let Some(slot) = slots.find(|slot| slot.context == context) {
                    slot.settle(answer);
                }
                cx.notify();
            });
        });
        self.fleet.contexts[index].start(task);
        cx.notify();
    }

    /// Reads every context again, with the TLS Secrets and the API check that were asked for. A read
    /// that is still running goes on, so a slow context does not hold a refresh of the others.
    fn refresh_fleet(&mut self, cx: &mut Context<Self>) {
        for index in 0..self.fleet.contexts.len() {
            if !self.fleet.contexts[index].fetching() {
                self.read_fleet_context(index, cx);
            }
        }
        self.read_fleet_apis(cx);
    }

    /// Checks every context against the typed version, or against the minor version after its own.
    /// The same version again keeps the reports until the new answers.
    fn check_fleet_apis(&mut self, cx: &mut Context<Self>) {
        let typed = self.fleet.target_version.read(cx).value().trim().to_owned();
        let target = (!typed.is_empty()).then_some(typed);
        let known = self.fleet.apis.as_ref();
        if known.is_none_or(|check| check.target != target) {
            let contexts = self.fleet.contexts.iter();
            self.fleet.apis = Some(ApiCheck {
                target,
                contexts: contexts
                    .map(|slot| Slot::new(slot.context.clone()))
                    .collect(),
            });
        }
        self.read_fleet_apis(cx);
    }

    /// Reads nothing before the user asks for a check.
    fn read_fleet_apis(&mut self, cx: &mut Context<Self>) {
        let namespaces = self.workspace_namespaces();
        let Some(check) = &mut self.fleet.apis else {
            return;
        };
        for slot in &mut check.contexts {
            if slot.fetching() {
                continue;
            }
            let context = slot.context.clone();
            let target = check.target.clone();
            let read = self.timings.measure(
                "get_fleet_api_compatibility",
                self.backend.fleet_api_compatibility(
                    context.clone(),
                    namespaces.clone(),
                    target.clone(),
                ),
            );
            slot.start(cx.spawn(async move |this, cx| {
                let answer = read.await;
                let _ = this.update(cx, |this, cx| {
                    // A check of another version has its own slots.
                    if let Some(check) = &mut this.fleet.apis
                        && check.target == target
                        && let Some(slot) = check
                            .contexts
                            .iter_mut()
                            .find(|slot| slot.context == context)
                    {
                        slot.settle(answer);
                    }
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    /// Whether the read in flight is the first that lists the context's TLS Secrets.
    fn reading_fleet_tls(&self, slot: &Slot<FleetContextReport>) -> bool {
        slot.fetching()
            && self.fleet.tls_contexts.contains(&slot.context)
            && slot.report().is_some_and(model::tls_not_requested)
    }

    /// The contexts of the shown group, in the workspace's order. Everything on the page is about
    /// them. Without a group, or when it is gone, they are all of them.
    fn shown_fleet(&self) -> Vec<&Slot<FleetContextReport>> {
        let groups = self.fleet_groups();
        let shown = self
            .fleet
            .shown_group
            .as_ref()
            .and_then(|key| groups.iter().find(|group| group.key == *key));
        self.fleet
            .contexts
            .iter()
            .filter(|slot| shown.is_none_or(|group| group.contexts.contains(&slot.context)))
            .collect()
    }

    fn fleet_groups(&self) -> Vec<model::Group> {
        model::groups(
            self.fleet.contexts.iter().map(|slot| slot.context.as_str()),
            &self.persisted.context_labels,
            self.fleet.grouping,
        )
    }

    pub(super) fn fleet_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // The launcher can save another source or workspace scope while the page stays open.
        self.follow_fleet_scope(cx);
        self.sync_fleet_pickers(window, cx);
        let count = self.fleet.contexts.len();
        let actions = vec![
            parts::action("fleet-refresh", Some("refresh-cw"), "Refresh fleet")
                .on_click(cx.listener(|this, _, _, cx| this.refresh_fleet(cx)))
                .into_any_element(),
            area::back(
                "Back to overview",
                |this, cx| this.open_page(Page::Overview, cx),
                cx,
            ),
        ];
        let body = if count == 0 {
            area::empty(
                "fleet-empty",
                "No contexts",
                "This workspace has no context to read.",
            )
        } else {
            let width = self.frame_width(window) - parts::REGION_INSET;
            parts::stack(16.)
                .child(self.fleet_contexts_region(width, cx))
                .child(self.fleet_findings_region(cx))
                .child(self.fleet_certificates_region(cx))
                .child(self.fleet_apis_region(width, cx))
                .into_any_element()
        };
        area::page("server", "Fleet", plural(count, "context"), actions, body)
    }
}
