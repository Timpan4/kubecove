//! One claim of the storage diagnosis, mirroring `StorageClaim.svelte`.
use super::super::controls::{Variant, button};
use super::super::details_tab::{ControlFocus, evidence_disclosure};
use super::super::surface::left_rule;
use super::super::timeline::signal_accent;
use super::{Inspector, label};
use crate::incident::SignalTone;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui::{self, Tone};
use gpui_kit::{Context, Div, SharedString, div, prelude::*, px};
use kubecove_lib::models::{
    ResourceDetailRow, StorageBinding, StorageClaimDiagnosis, StorageConsumer, StorageEvent,
    StorageFinding, StorageObject, StorageReadState, StorageSeverity,
};

fn read_label(state: StorageReadState) -> &'static str {
    match state {
        StorageReadState::Read => "Read",
        StorageReadState::Denied => "Permission denied",
        StorageReadState::Missing => "Not found",
        StorageReadState::Failed => "Could not read",
        StorageReadState::Truncated => "Partial list",
    }
}

fn binding_badge(binding: StorageBinding) -> (Tone, &'static str) {
    match binding {
        StorageBinding::Unbound => (Tone::Neutral, "No volume named"),
        StorageBinding::Verified => (Tone::Success, "Binding verified"),
        StorageBinding::Mismatch => (Tone::Error, "Binding mismatch"),
        StorageBinding::Reserved => (Tone::Neutral, "Volume reserved"),
        StorageBinding::Unclaimed => (Tone::Neutral, "Volume unclaimed"),
        StorageBinding::VolumeMissing => (Tone::Error, "Volume missing"),
        StorageBinding::Unverified => (Tone::Neutral, "Binding not verified"),
    }
}

/// What every Open button of one claim needs. `subject` is the open detail,
/// which gets no button.
struct Opener<'a, 'c> {
    claim: usize,
    subject: &'a StorageObject,
    busy: bool,
    cx: &'a mut Context<'c, Inspector>,
}

impl Opener<'_, '_> {
    fn is_subject(&self, object: &StorageObject) -> bool {
        self.subject.kind == object.kind
            && self.subject.name == object.name
            && self.subject.namespace == object.namespace
    }

    fn button(&mut self, slot: &str, object: &StorageObject) -> Option<impl IntoElement + use<>> {
        if self.is_subject(object) {
            return None;
        }
        let target = object.clone();
        Some(
            button(Variant::Outline, 20., self.busy)
                .id(SharedString::from(format!(
                    "storage-open:{}:{slot}",
                    self.claim
                )))
                .test_support()
                .aria_label(format!("Open {}", label(object)))
                .child(format!("Open {}", object.kind))
                .on_click(self.cx.listener(move |this, _, window, cx| {
                    this.open_storage_object(target.clone(), window, cx)
                })),
        )
    }
}

/// `flex flex-wrap items-center justify-between gap-2 py-1.5`.
fn split() -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .py(px(6.))
}

fn group(title: &'static str, rows: Vec<Div>) -> Div {
    // `border-b last:border-b-0`
    let last = rows.len().saturating_sub(1);
    div()
        .flex()
        .flex_col()
        .child(ui::muted(ui::semibold(ui::xs(title))).mb(px(4.)))
        .children(rows.into_iter().enumerate().map(move |(index, row)| {
            row.when(index < last, |row| {
                row.border_b_1().border_color(Tokens::border())
            })
        }))
}

fn facts(claim: usize, title: &'static str, rows: &[ResourceDetailRow]) -> Option<Div> {
    if rows.is_empty() {
        return None;
    }
    let rows = rows
        .iter()
        .map(|item| {
            div()
                .flex()
                .gap(px(8.))
                .py(px(6.))
                .child(
                    ui::muted(ui::xs(item.label.clone()))
                        .w(px(112.))
                        .flex_none(),
                )
                .child(
                    ui::semibold(ui::xs(item.value.clone()))
                        .flex_1()
                        .min_w_0()
                        .id(SharedString::from(format!(
                            "storage-row:{claim}:{title}:{}",
                            item.label
                        )))
                        .test_support()
                        .aria_label(item.value.clone()),
                )
        })
        .collect();
    Some(group(title, rows))
}

fn finding_card(index: usize, finding: &StorageFinding, opener: &mut Opener) -> impl IntoElement {
    let (accent, background) = signal_accent(match finding.severity {
        StorageSeverity::Error => SignalTone::Error,
        StorageSeverity::Warning => SignalTone::Warning,
        StorageSeverity::Info => SignalTone::Info,
    });
    let open = finding
        .next
        .as_ref()
        .and_then(|next| opener.button(&format!("finding:{index}"), next));
    div()
        .id(SharedString::from(format!(
            "storage-finding:{}:{index}",
            opener.claim
        )))
        .test_support()
        .aria_label(finding.title.clone())
        .aria_description(finding.detail.clone())
        .relative()
        .flex()
        .flex_wrap()
        .items_start()
        .justify_between()
        .gap(px(8.))
        .pl(px(14.))
        .pr(px(10.))
        .py(px(6.))
        .rounded(px(8.))
        .border_t_1()
        .border_r_1()
        .border_b_1()
        .border_color(Tokens::border())
        .bg(background)
        .child(left_rule(accent, 4., 7.))
        .child(
            div()
                .flex_1()
                .flex_basis(px(192.))
                .min_w_0()
                .child(ui::semibold(ui::xs(finding.title.clone())))
                .child(
                    ui::muted(ui::text(
                        finding.detail.clone(),
                        crate::design::tokens::COMPACT,
                        16.5,
                    ))
                    .mt(px(4.)),
                ),
        )
        .children(open)
}

fn related(claim: &StorageClaimDiagnosis, opener: &mut Opener) -> Option<Div> {
    let rows: Vec<_> = [
        Some(&claim.claim),
        claim.volume.as_ref(),
        claim.storage_class.as_ref(),
    ]
    .into_iter()
    .flatten()
    .filter(|link| !opener.is_subject(&link.object))
    .collect::<Vec<_>>()
    .into_iter()
    .map(|link| {
        let row = split().child(ui::xs(label(&link.object)).min_w_0());
        if link.state == StorageReadState::Read {
            row.children(opener.button(&link.object.kind, &link.object))
        } else {
            row.child(ui::resource_fact(ui::Tone::Neutral, read_label(link.state)))
        }
    })
    .collect();
    (!rows.is_empty()).then(|| group("Related objects", rows))
}

fn consumer_row(pod: &StorageConsumer, opener: &mut Opener) -> Div {
    let place = pod
        .node
        .as_ref()
        .map_or("Not scheduled".to_owned(), |node| format!("Node {node}"));
    let facts = format!(
        "{} · {place} · {} {}",
        pod.phase.as_deref().unwrap_or("Phase not reported"),
        if pod.ephemeral {
            "Ephemeral volume"
        } else {
            "Volume"
        },
        pod.volumes.join(", ")
    );
    split()
        .child(
            div()
                .min_w_0()
                .child(ui::semibold(ui::xs(pod.object.name.clone())))
                .child(ui::muted(ui::xs(facts))),
        )
        .children(opener.button(&format!("pod:{}", pod.object.name), &pod.object))
}

fn event_row(item: &StorageEvent) -> Div {
    div()
        .py(px(6.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .justify_between()
                .gap(px(8.))
                .child(ui::semibold(ui::xs(format!(
                    "{} · {}",
                    item.event.event_type, item.event.reason
                ))))
                .child(ui::muted(ui::xs(item.event.last_seen.clone()))),
        )
        .child(ui::muted(ui::xs(format!(
            "{}: {}",
            label(&item.object),
            item.event.message
        ))))
}

fn unread_pods(claim: &StorageClaimDiagnosis) -> Option<Div> {
    (claim.consumers_state != StorageReadState::Read).then(|| {
        div().py(px(6.)).child(ui::muted(ui::xs(format!(
            "{}. Other Pods may use this claim.",
            read_label(claim.consumers_state)
        ))))
    })
}

/// What was read about the claim, below its findings.
fn evidence(index: usize, claim: &StorageClaimDiagnosis, opener: &mut Opener) -> Div {
    let mut pods: Vec<_> = claim
        .consumers
        .iter()
        .map(|pod| consumer_row(pod, opener))
        .collect();
    if let Some(unread) = unread_pods(claim) {
        pods.push(unread);
    } else if pods.is_empty() {
        pods.push(div().py(px(6.)).child(ui::muted(ui::xs(
            "No Pod in this namespace uses the claim.",
        ))));
    }
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .children(facts(index, "Configured", &claim.configured))
        .children(facts(index, "Observed", &claim.observed))
        .children(related(claim, opener))
        .child(group("Pods using the claim", pods))
        .when(!claim.events.is_empty(), |card| {
            card.child(group(
                "Related Events",
                claim.events.iter().map(event_row).collect(),
            ))
        })
}

pub(super) fn card(
    index: usize,
    claim: &StorageClaimDiagnosis,
    subject: &StorageObject,
    busy: bool,
    evidence_open: bool,
    controls: &ControlFocus,
    cx: &mut Context<Inspector>,
) -> impl IntoElement + use<> {
    let mut opener = Opener {
        claim: index,
        subject,
        busy,
        cx,
    };
    let read = claim.claim.state == StorageReadState::Read;
    let (tone, binding) = binding_badge(claim.binding);
    let phase = if read {
        claim.phase.as_deref().unwrap_or("Phase not reported")
    } else {
        read_label(claim.claim.state)
    };
    let findings: Vec<_> = claim
        .findings
        .iter()
        .enumerate()
        .map(|(index, finding)| finding_card(index, finding, &mut opener).into_any_element())
        .collect();
    let is_subject = opener.is_subject(&claim.claim.object);
    // A closed disclosure must not hide that other Pods may use the claim.
    let unread_pods = unread_pods(claim).filter(|_| !is_subject && !evidence_open);
    let evidence = (is_subject || evidence_open).then(|| evidence(index, claim, &mut opener));
    let evidence = if is_subject {
        evidence
    } else {
        let name = claim.claim.object.name.clone();
        let toggle = move |this: &mut Inspector| {
            if let Some(storage) = this.storage_mut()
                && !storage.evidence.remove(&name)
            {
                storage.evidence.insert(name.clone());
            }
        };
        Some(evidence_disclosure(
            format!("storage-evidence:{index}"),
            &format!("claim {}", claim.claim.object.name),
            evidence,
            toggle,
            controls,
            opener.cx,
        ))
    };
    div()
        .id(SharedString::from(format!(
            "storage-claim:{}",
            claim.claim.object.name
        )))
        .test_support()
        .aria_label(format!("Claim {}", claim.claim.object.name))
        .when(read, |card| card.aria_description(binding))
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::evidence())
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(ui::semibold(ui::xs(claim.claim.object.name.clone())).min_w_0())
                .child(ui::resource_fact(ui::Tone::Neutral, phase.to_owned()))
                .when(read, |row| row.child(ui::status_badge(tone, binding))),
        )
        .when(findings.is_empty(), |card| {
            card.child(ui::muted(ui::xs(if claim.unknown.is_empty() {
                "No problem found in this read."
            } else {
                "No problem found in the evidence that could be read. See Unknown."
            })))
        })
        .children(findings)
        .children(facts(index, "Unknown", &claim.unknown))
        .children(unread_pods)
        .children(evidence)
}
