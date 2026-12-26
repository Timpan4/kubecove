//! The "Release operations" section of the open release: who manages it, and which operations it
//! allows now. Rust decides both.

use super::model;
use super::parts::{alert, column, loading, note, warning};
use crate::helm;
use crate::inspector::controls::{Variant, button};
use crate::inspector::request::Query;
use crate::inspector::{Inspector, area};
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::base::A11yDisabledExt;
use gpui_kit::{AnyElement, ClickEvent, Context, Role, SharedString, div, prelude::*, px};
use kubecove_lib::models::{
    HelmOperationAvailability, HelmOperationState, HelmOperationStateRequest, HelmOperationTarget,
    HelmReleaseOwner, HelmReleaseSummary, HelmStorageKind,
};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// As long as the details of the release stay fresh.
const FRESH: Duration = Duration::from_secs(15);

/// The state of the selected release. Replacing it cancels its read.
#[derive(Default)]
pub(super) struct ReleaseState {
    release: Option<HelmReleaseSummary>,
    read: Query<Rc<HelmOperationState>>,
    read_at: Option<Instant>,
}

impl ReleaseState {
    /// The next look reads again. What shows stays until then.
    pub(super) fn expire(&mut self) {
        self.read_at = None;
        self.read.cancel();
    }

    pub(super) fn cancel(&mut self) {
        self.read.cancel();
    }

    fn of(&self, release: &HelmReleaseSummary) -> bool {
        self.release
            .as_ref()
            .is_some_and(|own| helm::same_name(own, release))
    }

    pub(super) fn state(&self) -> Option<&Rc<HelmOperationState>> {
        self.read.data()
    }
}

pub(super) fn storage_kind(release: &HelmReleaseSummary) -> HelmStorageKind {
    if release.storage_kind == "ConfigMap" {
        HelmStorageKind::ConfigMap
    } else {
        HelmStorageKind::Secret
    }
}

/// Who writes this release besides Helm. Without evidence it says so, and a gap in the evidence is
/// never shown as "nobody".
pub(super) fn owners(
    owners: &[HelmReleaseOwner],
    gap: Option<&str>,
    prefix: &str,
) -> Vec<AnyElement> {
    let mut shown: Vec<AnyElement> = owners
        .iter()
        .enumerate()
        .map(|(index, owner)| {
            let title = format!("Managed by {}", model::object_title(&owner.object));
            let (message, source) = (owner.message.clone(), owner.durable_source.clone());
            column(2.)
                .p(px(10.))
                .rounded(px(8.))
                .border_1()
                .border_color(crate::theme::Palette::amber500(0.3))
                .bg(crate::theme::Palette::amber500(0.1))
                .child(ui::medium(ui::xs(title.clone())))
                .child(ui::xs(message.clone()))
                .child(ui::muted(ui::xs(source.clone())))
                .id(SharedString::from(format!("{prefix}-owner:{index}")))
                .test_support()
                .role(Role::Note)
                .aria_label(title)
                .aria_description(format!("{message}\n{source}"))
                .into_any_element()
        })
        .collect();
    shown.extend(gap.map(|gap| warning(format!("{prefix}-owners-gap"), gap.to_owned())));
    shown
}

impl Inspector {
    /// Follows the selected release: reads its state, and drops the state of another one.
    pub(in crate::inspector) fn sync_helm_release(&mut self, cx: &mut Context<Self>) {
        let page = &self.helm_page;
        let release = page
            .selected
            .and_then(|index| page.releases().get(index).cloned());
        let own = &mut self.helm_operations.release;
        let Some(release) = release else {
            *own = ReleaseState::default();
            return;
        };
        if !own.of(&release) {
            *own = ReleaseState::default();
        }
        let same_revision =
            (own.release.as_ref()).is_some_and(|own| own.revision == release.revision);
        let now = cx.background_executor().now();
        let fresh =
            own.read.fetching() || (own.read_at).is_some_and(|at| now.duration_since(at) < FRESH);
        if same_revision && fresh {
            return;
        }
        let request = HelmOperationStateRequest {
            target: HelmOperationTarget {
                cluster_context: release.cluster.clone(),
                namespace: release.namespace.clone(),
                name: release.name.clone(),
            },
            storage_kind: storage_kind(&release),
            kubeconfig_env_var: None,
        };
        own.release = Some(release);
        own.read.clear_failure();
        own.read.clear_refresh_error();
        let backend = self.backend.clone();
        let read = crate::read_retry::read(cx.background_executor().clone(), move || {
            backend.helm_operation_state(request.clone())
        });
        let read = self.timings.measure("get_helm_operation_state", read);
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                let own = &mut this.helm_operations.release;
                if result.is_ok() {
                    own.read_at = Some(cx.background_executor().now());
                }
                own.read.settle(result.map(Rc::new));
                cx.notify();
            });
        });
        self.helm_operations.release.read.start(task);
        cx.notify();
    }

    /// The section renders as a list item after the frame, so its loading phase is observed here.
    pub(in crate::inspector) fn observe_helm_operations_loading(&self) {
        let own = &self.helm_operations.release;
        self.loading.phase(
            "helm-operations",
            own.release.is_some() && own.read.pending(),
        );
    }

    /// The section at the end of the open release's details card.
    pub(in crate::inspector) fn helm_release_operations(
        &self,
        release: &HelmReleaseSummary,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let own = &self.helm_operations.release;
        let phase = self
            .loading
            .phase("helm-operations", own.of(release) && own.read.pending());
        let body = if phase.shown() {
            loading("helm-operations-loading", "Reading the release state")
        } else if !phase.ready() || !own.of(release) {
            div().into_any_element()
        } else if let Some(state) = own.state() {
            self.helm_operation_rows(state, cx)
        } else {
            column(8.)
                .items_start()
                .children(own.read.failure().map(|error| {
                    alert(
                        "helm-operations-error",
                        format!("Release operations unavailable: {}", error.message),
                    )
                }))
                .child(self.helm_state_retry(cx))
                .into_any_element()
        };
        area::section("Release operations", body)
    }

    fn helm_state_retry(&self, cx: &mut Context<Self>) -> AnyElement {
        button(Variant::Outline, 24., false)
            .id("helm-operations-retry")
            .test_support()
            .role(Role::Button)
            .aria_label("Read the release state again")
            .child("Try again")
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.helm_operations.release.expire();
                this.sync_helm_release(cx);
            }))
            .into_any_element()
    }

    fn helm_operation_rows(
        &self,
        state: &HelmOperationState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let status = match state.current_revision {
            Some(revision) => format!("{}, revision {revision}", model::condition(state.status)),
            None => model::condition(state.status).to_owned(),
        };
        let refresh_error = self.helm_operations.release.read.refresh_error();
        let mut body = column(10.).child(
            ui::medium(ui::xs(status.clone()))
                .id("helm-operations-status")
                .test_support()
                .aria_label(status),
        );
        body = body
            .children(
                state
                    .status_message
                    .clone()
                    .map(|message| note("helm-operations-message", message)),
            )
            .children(owners(
                &state.owners,
                state.owners_gap.as_deref(),
                "helm-operations",
            ))
            .children(refresh_error.map(|error| {
                alert(
                    "helm-operations-stale",
                    format!("The release state may be old. {}", error.message),
                )
            }))
            .children(refresh_error.map(|_| self.helm_state_retry(cx)));
        for operation in &state.operations {
            body = body.child(Self::helm_operation_row(operation, cx));
        }
        body.into_any_element()
    }

    fn helm_operation_row(
        operation: &HelmOperationAvailability,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kind = operation.operation;
        let label = model::action(kind);
        let enabled = operation.available;
        let reason = operation
            .blocked_reason
            .clone()
            .filter(|_| !enabled)
            .map(SharedString::from);
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(
                button(Variant::Outline, 28., !enabled)
                    .id(SharedString::from(format!("helm-operation-open:{label}")))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(label)
                    .when_some(reason.clone(), |button, reason| {
                        button.aria_description(reason)
                    })
                    .child(label)
                    .when(enabled, |button| {
                        button.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.open_helm_operation(kind, window, cx);
                        }))
                    })
                    .a11y_disabled(!enabled),
            )
            .children(reason.clone().map(|reason| {
                ui::xs(reason)
                    .text_color(Tokens::muted_foreground())
                    .flex_1()
                    .min_w(px(160.))
            }))
            .id(SharedString::from(format!("helm-operation:{label}")))
            .test_support()
            .role(Role::Group)
            .aria_label(label)
            .when_some(reason, |row, reason| row.aria_description(reason))
            .into_any_element()
    }
}
