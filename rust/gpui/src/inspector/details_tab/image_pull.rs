//! Pod-only "Image pull evidence" cards in the Details tab, mirroring
//! `PodImagePullEvidence.svelte` and `pod-image-pull-evidence.ts`. Only a current
//! `waiting` state with an image-pull reason qualifies; the Pod status never proves
//! why a pull failed, so the card states what was attempted and what was reported.

use super::super::detail::ResourceDetail;
use super::{metadata_card, row};
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui::{self, Tone};
use gpui_kit::{Div, div, prelude::*, px};
use serde_json::{Map, Value};

const PULL_REASONS: [&str; 2] = ["ErrImagePull", "ImagePullBackOff"];
const EPHEMERAL: &str = "Ephemeral container";
const NOT_REPORTED: &str = "Not reported in Pod status";
const NOTE: &str = "Pod status reports an image pull failure. Check the Events tab for any related Failed or BackOff entries.";

/// One container whose current waiting reason is an image pull failure.
pub(super) struct PullEvidence {
    title: &'static str,
    pub(super) container: String,
    image: Option<String>,
    pub(super) reason: String,
    pub(super) message: Option<String>,
    previous_state: Option<String>,
}

impl PullEvidence {
    pub(super) fn ephemeral(&self) -> bool {
        self.title == EPHEMERAL
    }
}

/// The containers of the open Pod that are failing to pull an image.
pub(super) fn evidence(detail: &ResourceDetail) -> Vec<PullEvidence> {
    let summary = &detail.data.summary;
    if summary.dynamic == Some(true) || summary.api_version.as_deref() != Some("v1") {
        return Vec::new();
    }
    pull_evidence(detail.data.status.as_ref(), &summary.kind)
}

/// The section, or `None` when no container is failing to pull an image.
pub(super) fn image_pull_section(evidence: &[PullEvidence]) -> Option<Div> {
    if evidence.is_empty() {
        return None;
    }
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                ui::muted(ui::caps("Image pull evidence", 12.))
                    .id("image-pull-title")
                    .test_support()
                    .aria_label("Image pull evidence"),
            )
            .children(evidence.iter().map(evidence_card))
            .child(
                div()
                    .p(px(8.))
                    .rounded(px(8.))
                    .bg(Tokens::background().opacity(0.4))
                    .child(ui::muted(ui::xs(NOTE))),
            ),
    )
}

fn evidence_card(item: &PullEvidence) -> Div {
    let value = |field: &str, text: &str| {
        ui::semibold(ui::xs(text.to_owned()))
            .w_full()
            .min_w_0()
            .id(gpui_kit::SharedString::from(format!(
                "pull:{}:{}:{field}",
                item.title, item.container
            )))
            .test_support()
            .aria_label(text.to_owned())
            .overflow_x_scroll()
    };
    metadata_card(
        &format!("{} · {}", item.title, item.container),
        vec![
            row(
                "Image",
                value("image", item.image.as_deref().unwrap_or(NOT_REPORTED)),
            ),
            row(
                "Current state",
                ui::status_badge(Tone::Error, format!("waiting - {}", item.reason)),
            ),
            row(
                "Kubelet message",
                value("message", item.message.as_deref().unwrap_or(NOT_REPORTED)),
            ),
            row(
                "Previous state",
                value(
                    "previous",
                    item.previous_state.as_deref().unwrap_or("None reported"),
                ),
            ),
        ],
    )
}

/// Init, regular and ephemeral containers, in that order, for a Pod only.
pub(super) fn pull_evidence(status: Option<&Value>, kind: &str) -> Vec<PullEvidence> {
    let Some(status) = status.filter(|_| kind == "Pod") else {
        return Vec::new();
    };
    let mut evidence = Vec::new();
    for (key, title) in [
        ("initContainerStatuses", "Init container"),
        ("containerStatuses", "Container"),
        ("ephemeralContainerStatuses", EPHEMERAL),
    ] {
        let Some(items) = status.get(key).and_then(Value::as_array) else {
            continue;
        };
        for item in items.iter().filter_map(Value::as_object) {
            let Some((state, body)) = state_entry(item.get("state")) else {
                continue;
            };
            if state != "waiting" {
                continue;
            }
            let Some(reason) =
                text(body, "reason").filter(|reason| PULL_REASONS.contains(&reason.as_str()))
            else {
                continue;
            };
            evidence.push(PullEvidence {
                title,
                container: text(item, "name").unwrap_or_else(|| "Name not reported".to_owned()),
                image: text(item, "image"),
                reason,
                message: text(body, "message"),
                previous_state: previous_state(item.get("lastState")),
            });
        }
    }
    evidence
}

/// The first object-valued entry of a container state: `{ "waiting": {...} }`.
fn state_entry(state: Option<&Value>) -> Option<(&str, &Map<String, Value>)> {
    state?
        .as_object()?
        .iter()
        .find_map(|(name, body)| body.as_object().map(|body| (name.as_str(), body)))
}

/// A non-empty string field; empty strings count as not reported.
fn text(map: &Map<String, Value>, key: &str) -> Option<String> {
    map.get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
}

/// `terminated - Error (exit 1)`, matching the Containers table state wording.
fn previous_state(last_state: Option<&Value>) -> Option<String> {
    let (state, body) = state_entry(last_state)?;
    let base = match text(body, "reason") {
        Some(reason) => format!("{state} - {reason}"),
        None => state.to_owned(),
    };
    Some(match body.get("exitCode").and_then(Value::as_i64) {
        Some(code) => format!("{base} (exit {code})"),
        None => base,
    })
}
