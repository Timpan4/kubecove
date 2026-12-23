//! Storage diagnosis of the open PersistentVolumeClaim or Pod, mirroring
//! `StorageDiagnosis.svelte`. The backend writes the facts, gaps and findings,
//! so both clients show the same text. Opening a named object reads it again
//! and refuses one whose UID differs from the diagnosed object.

mod claim;

use super::Inspector;
use super::controls::{Variant, button};
use super::detail::{Detail, ResourceDetail};
use super::loading::{LoadingDelays, Phase};
use super::partial;
use super::request::{Fetch, Query};
use crate::model::exact_timestamp;
use crate::preferences::TimestampTimezone;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{AnyElement, Context, IntoElement, Window, div, prelude::*, px};
use kubecove_lib::models::{
    AppErrorKind, ResourceDetailsFull, ResourceSummary, StorageDiagnosis, StorageObject,
    redact_sensitive_detail,
};
use std::collections::HashSet;

const REPLACED: &str = "The original object is unavailable or has been replaced.";

#[derive(Default)]
pub(super) struct StorageState {
    query: Query<StorageDiagnosis>,
    /// The read of an object the user opens. It ends with this detail.
    opening: Fetch<()>,
    /// The claims whose evidence is open, by name. A claim that is itself open always shows it.
    evidence: HashSet<String>,
}

impl StorageState {
    pub(super) fn data(&self) -> Option<&StorageDiagnosis> {
        self.query.data()
    }
}

fn supported(resource: &ResourceSummary) -> bool {
    resource.dynamic != Some(true)
        && resource.namespace.is_some()
        && resource
            .api_version
            .as_deref()
            .is_none_or(|version| version == "v1")
        && matches!(resource.kind.as_str(), "PersistentVolumeClaim" | "Pod")
}

fn uid(data: &ResourceDetailsFull) -> Option<String> {
    data.metadata["uid"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| data.summary.uid.clone())
}

fn label(object: &StorageObject) -> String {
    format!("{}/{}", object.kind, object.name)
}

/// A recreated object has the diagnosed name and another UID.
fn is_object(object: &StorageObject, cluster: &str, data: &ResourceDetailsFull) -> bool {
    let row = &data.summary;
    row.cluster == cluster
        && row.kind == object.kind
        && row.name == object.name
        && row.namespace == object.namespace
        && (object.uid.is_none() || object.uid == uid(data))
}

impl Inspector {
    fn storage_mut(&mut self) -> Option<&mut StorageState> {
        match &mut self.detail {
            Detail::Ready(detail) => Some(&mut detail.storage),
            _ => None,
        }
    }

    /// Reads the open claim's or Pod's storage. The detail owns the read, so
    /// leaving the detail cancels it.
    pub(super) fn load_storage(&mut self, cx: &mut Context<Self>) {
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        if !supported(&detail.data.summary) || detail.storage.query.fetching() {
            return;
        }
        let read = self
            .backend
            .storage_diagnosis(detail.data.summary.clone(), uid(&detail.data));
        let read = self.timings.measure("get_storage_diagnosis", read);
        detail.storage.query.start(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(storage) = this.storage_mut() {
                    storage.query.settle(result);
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn open_storage_object(
        &mut self,
        object: StorageObject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        if detail.storage.opening.loading() {
            return;
        }
        let cluster = detail.data.summary.cluster.clone();
        let read = self.backend.event_target(
            cluster.clone(),
            object.kind.clone(),
            object.name.clone(),
            object.namespace.clone(),
        );
        let read = self.timings.measure("get_resource_details", read);
        detail.storage.opening = Fetch::start(cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(storage) = this.storage_mut() else {
                    return;
                };
                storage.opening = Fetch::Idle;
                let message = match result {
                    Ok(data) if is_object(&object, &cluster, &data) => {
                        // The detail may have gained a draft or exec session during the read.
                        this.navigate_or_defer(window, cx, move |this, window, cx| {
                            let resource = data.summary.clone();
                            this.close_detail(cx);
                            this.visit_resource(&resource, cx);
                            this.show_loaded_detail(resource, None, Ok(data), window, cx);
                        });
                        cx.notify();
                        return;
                    }
                    Ok(_) => REPLACED.to_owned(),
                    Err(error) => match error.kind {
                        AppErrorKind::NotFound => REPLACED.to_owned(),
                        AppErrorKind::Forbidden => {
                            format!("Permission denied to get this {}.", object.kind)
                        }
                        _ => format!("Could not read this {}.", object.kind),
                    },
                };
                storage.opening = Fetch::Failed(format!("{}: {message}", label(&object)));
                cx.notify();
            });
        }));
        cx.notify();
    }
}

fn error_line(id: &'static str, message: String) -> impl IntoElement {
    ui::xs(message.clone())
        .text_color(Tokens::destructive())
        .id(id)
        .test_support()
        .aria_label(message)
}

pub(super) fn section(
    detail: &ResourceDetail,
    loading: &LoadingDelays,
    timezone: TimestampTimezone,
    cx: &mut Context<Inspector>,
) -> Option<AnyElement> {
    if !supported(&detail.data.summary) {
        return None;
    }
    let StorageState {
        query,
        opening,
        evidence,
    } = &detail.storage;
    match loading.phase("detail-storage", query.pending()) {
        Phase::Waiting => return None,
        Phase::Shown => {
            return Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(ui::spinner(12., Tokens::muted_foreground()))
                    .child(ui::muted(ui::xs("Reading storage")))
                    .into_any_element(),
            );
        }
        Phase::Ready => {}
    }
    let data = query.data();
    if data.is_some_and(|data| data.claims.is_empty()) {
        return None;
    }
    let error = query.failure().or_else(|| query.refresh_error());
    let fetching = query.fetching();
    let header = div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(ui::muted(ui::caps("Storage diagnosis", 12.)))
                .children(
                    data.and_then(partial::storage)
                        .map(|label| partial::badge("storage-partial", label)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .when_some(data, |row, data| {
                    let read_at = exact_timestamp(&data.read_at, timezone)
                        .unwrap_or_else(|| data.read_at.clone());
                    row.child(ui::muted(ui::xs(format!("Read at {read_at}"))))
                })
                .child(
                    button(Variant::Outline, 20., fetching)
                        .id("storage-refresh")
                        .test_support()
                        .aria_label("Refresh storage diagnosis")
                        .child(if fetching { "Reading…" } else { "Refresh" })
                        .on_click(cx.listener(|this, _, _, cx| this.load_storage(cx))),
                ),
        );
    Some(
        div()
            .id("storage-diagnosis")
            .test_support()
            .aria_label("Storage diagnosis")
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(header)
            .when_some(error, |section, error| {
                let message = if error.kind == AppErrorKind::Forbidden {
                    "Permission denied to read this storage.".to_owned()
                } else {
                    format!(
                        "Could not read storage: {}",
                        redact_sensitive_detail(&error.message)
                    )
                };
                section
                    .child(error_line("storage-error", message))
                    .when(data.is_some(), |section| {
                        section.child(ui::muted(ui::xs("Showing the last successful read.")))
                    })
            })
            .when_some(opening.failure(), |section, message| {
                section.child(error_line("storage-open-error", message.to_owned()))
            })
            .children(data.into_iter().flat_map(|data| {
                data.claims
                    .iter()
                    .enumerate()
                    .map(|(index, claim)| {
                        let evidence = evidence.contains(&claim.claim.object.name);
                        let controls = &detail.sections.controls;
                        let busy = opening.loading();
                        claim::card(index, claim, &data.subject, busy, evidence, controls, cx)
                    })
                    .collect::<Vec<_>>()
            }))
            .when_some(
                data.map(|data| data.omitted_claims)
                    .filter(|count| *count > 0),
                |section, count| {
                    section.child(ui::muted(ui::xs(format!(
                        "{count} more claims were not read."
                    ))))
                },
            )
            .into_any_element(),
    )
}
