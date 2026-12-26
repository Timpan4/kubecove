//! The Capacity section of the Details tab: what keeps a workload from its capacity, then the
//! chain from the Pod to its nodes. `CapacityChain.svelte`.
//!
//! The read lists every node and Pod, so it only starts when the user asks. The state belongs to
//! the open detail: closing it or opening another object drops the state and cancels the read.

use super::Inspector;
use super::area;
use super::detail::{Detail, ResourceDetail};
use super::details_tab::{SectionId, capacity_cards, evidence_disclosure, section_link};
use super::request::Query;
use crate::model::exact_timestamp;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{AnyElement, Context, Window, div, prelude::*, px};
use kubecove_lib::models::{
    CapacityChain as Chain, CapacityChainRequest, ResourceSummary, redact_sensitive_detail,
};

/// `capacityApplies` in `capacity-chain.ts`.
const KINDS: &[(&str, &str)] = &[
    ("Pod", "v1"),
    ("Deployment", "apps/v1"),
    ("ReplicaSet", "apps/v1"),
    ("StatefulSet", "apps/v1"),
    ("DaemonSet", "apps/v1"),
    ("Job", "batch/v1"),
];

pub(super) struct CapacityChain {
    /// The open object, with the UID the user opened.
    target: ResourceSummary,
    read: Query<Box<Chain>, String>,
    evidence_open: bool,
}

impl CapacityChain {
    /// `None` for an object without this section.
    pub(super) fn new(
        detail: &ResourceDetail,
        _window: &mut Window,
        _cx: &mut Context<Inspector>,
    ) -> Option<Self> {
        Some(Self {
            target: area::target(detail, KINDS)?,
            read: Query::default(),
            evidence_open: false,
        })
    }

    fn request(&self) -> Option<CapacityChainRequest> {
        let target = &self.target;
        Some(CapacityChainRequest {
            cluster_context: target.cluster.clone(),
            kind: target.kind.clone(),
            name: target.name.clone(),
            namespace: target.namespace.clone()?,
            uid: target.uid.clone(),
            kubeconfig_env_var: None,
        })
    }
}

fn problem(id: &'static str, text: String) -> AnyElement {
    ui::xs(text.clone())
        .text_color(Tokens::destructive())
        .id(id)
        .test_support()
        .role(gpui_kit::Role::Status)
        .aria_label(text)
        .into_any_element()
}

impl Inspector {
    /// Runs when the Details tab opens. Nothing is read before the user asks.
    pub(super) fn load_capacity_chain(&mut self, _cx: &mut Context<Self>) {}

    fn explain_capacity(&mut self, cx: &mut Context<Self>) {
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        let Some(state) = &mut detail.capacity_chain else {
            return;
        };
        let Some(request) = state.request() else {
            return;
        };
        let read = self.backend.capacity_chain(request);
        let read = self.timings.measure("get_capacity_chain", read);
        state.read.clear_failure();
        state.read.start(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                // The detail owns this read, so it only settles the detail that started it.
                if let Detail::Ready(detail) = &mut this.detail
                    && let Some(state) = &mut detail.capacity_chain
                {
                    let result = result.map(Box::new);
                    let result = result.map_err(|error| redact_sensitive_detail(&error.message));
                    state.read.settle(result);
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn capacity_chain_section(
        &self,
        detail: &ResourceDetail,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = detail.capacity_chain.as_ref()?;
        let fetching = state.read.fetching();
        let pending = state.read.pending();
        let asked = fetching || !pending;
        let phase = self.loading.phase("capacity", fetching && pending);
        let data = state.read.data().filter(|_| phase.ready());
        let timezone = self.persisted.preferences.timestamp_timezone;
        let status = match data {
            _ if phase.shown() => Some(area::note("capacity-loading", "Reading capacity".into())),
            Some(chain) => {
                let read_at = exact_timestamp(&chain.read_at, timezone);
                let read_at = read_at.unwrap_or_else(|| chain.read_at.clone());
                Some(area::note("capacity-read-at", format!("Read {read_at}")))
            }
            None if !asked => Some(area::note(
                "capacity-scope",
                format!(
                    "Compares what this {} requests with its autoscalers, quotas and nodes. Reads every node and Pod.",
                    state.target.kind
                ),
            )),
            None => None,
        };
        let (text, name) = match asked {
            true => ("Refresh", "Refresh capacity"),
            false => ("Explain capacity", "Explain capacity"),
        };
        let read = |this: &mut Self, cx: &mut Context<Self>| this.explain_capacity(cx);
        let failure = match (state.read.failure(), state.read.refresh_error()) {
            (Some(error), _) => Some(format!("Capacity unavailable: {error}")),
            (_, Some(error)) => Some(format!("Capacity refresh failed: {error}")),
            _ => None,
        };
        let body = div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .when(!asked, |row| row.flex_col().items_start())
                    .when(asked, |row| row.flex_wrap().items_center())
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .when(!asked, |line| line.w_full().min_w_0())
                            .when(asked, |line| line.flex_1().min_w(px(180.)))
                            .gap(px(8.))
                            .when(phase.shown(), |status| {
                                status.child(ui::spinner(16., Tokens::muted_foreground()))
                            })
                            .children(status.map(|text| div().flex_1().min_w_0().child(text))),
                    )
                    .child(area::read_button(
                        "capacity-read",
                        text,
                        name,
                        fetching,
                        read,
                        cx,
                    )),
            )
            .children(
                failure
                    .filter(|_| phase.ready())
                    .map(|text| problem("capacity-failure", text)),
            )
            .children(data.map_or_default(|chain| self.capacity_answer(detail, state, chain, cx)));
        Some(area::section("Capacity", body))
    }

    fn capacity_answer(
        &self,
        detail: &ResourceDetail,
        state: &CapacityChain,
        chain: &Chain,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let timezone = self.persisted.preferences.timestamp_timezone;
        let cards = capacity_cards(chain, detail, timezone, state.evidence_open, cx);
        let controls = &detail.sections.controls;
        let mut parts = cards.lead;
        parts.extend(cards.stated.map(|text| {
            let id = "capacity-diagnosis".to_owned();
            section_link(id, &text, SectionId::Diagnosis, controls, cx)
        }));
        if cards.has_evidence {
            let toggle = |this: &mut Self| {
                if let Detail::Ready(detail) = &mut this.detail
                    && let Some(state) = &mut detail.capacity_chain
                {
                    state.evidence_open = !state.evidence_open;
                }
            };
            let disclosure = evidence_disclosure(
                "capacity-evidence".into(),
                SectionId::Capacity.title(),
                cards.evidence,
                toggle,
                controls,
                cx,
            );
            parts.push(disclosure.into_any_element());
        }
        let unopened = detail.diagnosis.capacity_target_failure();
        parts.extend(unopened.map(|text| problem("capacity-target-failure", text.to_owned())));
        parts
    }
}
