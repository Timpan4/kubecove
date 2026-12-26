//! The Argo CD inspector uses the selected transport and canonical Application.
//! Connection credentials and operation reviews stay behind the Rust backend.

use super::super::controls::{self, Variant};
use super::super::detail::{Detail, DetailTab, ResourceDetail, available};
use super::super::feedback::Disclosure;
use super::super::request::Fetch;
use super::super::{Inspector, surface};
use super::panels::{delivery, navigator};
use super::snapshot::{DiffView, snapshot};
use crate::argo_app::{ArgoView, Change, deployments, identity_key, operation_label};
use crate::model::health_source;
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Palette, Tokens};
use crate::ui;
use gpui_kit::{AnyElement, Context, Div, SharedString, Task, Window, div, prelude::*, px};
use kubecove_lib::models::{
    AppError, ArgoApplicationHistory, ArgoApplicationInspector, ArgoApplicationRef,
    ArgoManagedResource,
};
use std::sync::Arc;

mod comparison;
mod editors;

enum ArgoLoad {
    Loading,
    Ready(Box<ArgoView>),
    Failed(AppError),
}

pub(in crate::inspector) struct ArgoTab {
    load: ArgoLoad,
    /// The change navigator's focused resource, by index into `changes`.
    pub(super) focus: Option<usize>,
    pub(super) view: DiffView,
    /// Removals whose live YAML is shown, and diffs shown in full.
    pub(super) expanded: Vec<usize>,
    pub(super) full: Vec<usize>,
    /// Each change's diff line colors, by index into `changes`.
    pub(super) highlights: Vec<Arc<[super::highlight::Highlights]>>,
    evidence: bool,
    pub(super) inspector: Option<ArgoApplicationInspector>,
    pub(super) operation: super::operations::Phase,
    pub(super) options: super::options::Options,
    /// Each change's desired and live editors, by index into `changes`.
    pub(super) editors: Vec<editors::Editors>,
    /// The snapshot read. A reload builds a new tab state, which cancels it.
    _task: Option<Task<()>>,
    /// The focused resource's connected comparison. Its result lands in
    /// `inspector.comparisons`, so `Ready` carries nothing.
    comparison: Fetch<()>,
    /// What Argo CD offers for the focused resource, on the connected transport only.
    pub(super) actions: super::resource_actions::Actions,
    pub(super) refresh_options: bool,
    window: gpui_kit::AnyWindowHandle,
}

impl ArgoTab {
    pub(super) fn configured_revision(&self) -> &str {
        match &self.load {
            ArgoLoad::Ready(view) => &view.configured_revision,
            ArgoLoad::Loading | ArgoLoad::Failed(_) => "Revision unavailable",
        }
    }

    pub(super) fn multi_source(&self) -> bool {
        matches!(&self.load, ArgoLoad::Ready(view) if view.multi_source)
    }

    fn focused_change(&self) -> Option<&Change> {
        match &self.load {
            ArgoLoad::Ready(view) => view.changes.get(self.focus?),
            ArgoLoad::Loading | ArgoLoad::Failed(_) => None,
        }
    }

    pub(super) fn focused_resource(&self) -> Option<&ArgoManagedResource> {
        let key = &self.focused_change()?.key;
        self.inspector
            .as_ref()?
            .resources
            .iter()
            .find(|resource| identity_key(resource).as_ref() == Some(key))
    }
}

impl Inspector {
    /// Shows a newer operation state in the open tab, so its operation buttons follow what Argo CD
    /// runs, and the deployment history, so a rollback goes back from the current one. The rest of
    /// the snapshot stays until a reload.
    pub(super) fn adopt_argo_operation(
        &mut self,
        snapshot: &ArgoApplicationInspector,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.argo_tab_state() else {
            return;
        };
        let Some(shown) = state.inspector.as_mut().filter(|shown| {
            shown.application.context == snapshot.application.context
                && shown.application.uid.is_some()
                && shown.application.uid == snapshot.application.uid
        }) else {
            return;
        };
        shown.operation_state.clone_from(&snapshot.operation_state);
        shown.operation_requested = snapshot.operation_requested;
        shown
            .refresh_requested
            .clone_from(&snapshot.refresh_requested);
        if let ArgoLoad::Ready(view) = &mut state.load {
            view.operation_state = operation_label(snapshot.operation_state.as_ref());
            view.history = deployments(&snapshot.history);
        }
        let ids = |history: &[ArgoApplicationHistory]| -> Vec<_> {
            history.iter().map(|entry| entry.id).collect()
        };
        if ids(&shown.history) == ids(&snapshot.history) {
            return;
        }
        shown.history.clone_from(&snapshot.history);
        let (handle, tab) = (state.window, cx.weak_entity());
        // The observer that calls this has no window.
        cx.defer(move |cx| {
            let _ = cx.update_window(handle, |_, window, cx| {
                tab.update(cx, |this, cx| {
                    if let Some(state) = this.argo_tab_state()
                        && let Some(shown) = &state.inspector
                    {
                        state.options.list_history(&shown.history, window, cx);
                    }
                })
            });
        });
    }

    pub(super) fn argo_tab_state(&mut self) -> Option<&mut ArgoTab> {
        match &mut self.detail {
            Detail::Ready(detail) => detail.argo.as_mut(),
            _ => None,
        }
    }

    /// Reads the inspector snapshot the first time the tab opens.
    pub(in crate::inspector) fn open_argo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let connection_id = self.argo_detail_connection_id();
        let workspace_id = self.argo_workspace_id();
        let source = self.argo_source_key().map(str::to_owned);
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        // A changed connection asks for this whatever object is open.
        if detail.argo.is_some() || !available(DetailTab::Argo, &detail.data.summary) {
            return;
        }
        let summary = detail.data.summary.clone();
        let read = self.backend.inspect_argo(crate::backend::ArgoInspection {
            connection_id,
            source,
            application: ArgoApplicationRef {
                name: summary.name.clone(),
                namespace: summary.namespace.clone(),
                project: None,
                resource_version: None,
                uid: None,
                api_version: summary.api_version.clone(),
                context: Some(summary.cluster.clone()),
                workspace_id: Some(workspace_id),
            },
        });
        let yaml = detail.data.yaml.clone();
        let theme = gpui_kit::component::Theme::global(cx)
            .highlight_theme
            .clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            // The view, its diff highlights and its default prune are built off
            // the UI thread. The job owns its highlighter and reuses it across
            // the snapshot's changes, so cancelling the job takes nothing from
            // the UI.
            let prepared = cx
                .background_executor()
                .spawn(async move {
                    let mut parser = None;
                    result.map(|inspector| {
                        let view = ArgoView::new(&inspector, &summary, &yaml);
                        let highlights: Vec<_> = view
                            .changes
                            .iter()
                            .map(|change| {
                                Arc::from(super::highlight::lines(
                                    &mut parser,
                                    change.diff.as_deref().unwrap_or_default(),
                                    &theme,
                                ))
                            })
                            .collect();
                        (Box::new(view), highlights, inspector)
                    })
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Detail::Ready(detail) = &mut this.detail else {
                    return;
                };
                if let Some(state) = detail.argo.as_mut() {
                    state.load = match prepared {
                        Ok((view, highlights, inspector)) => {
                            state.highlights = highlights;
                            state.options.list_history(&inspector.history, window, cx);
                            state.inspector = Some(inspector);
                            state.options.prune = Some(view.default_prune);
                            state.options.default_prune = view.default_prune;
                            state.options.revision = cx.new(|cx| {
                                gpui_kit::component::input::InputState::new(window, cx)
                                    .placeholder(view.configured_revision.clone())
                            });
                            ArgoLoad::Ready(view)
                        }
                        Err(error) => ArgoLoad::Failed(error),
                    };
                }
                this.ensure_argo_editors(window, cx);
                cx.notify();
            });
        });
        detail.argo = Some(ArgoTab {
            load: ArgoLoad::Loading,
            focus: None,
            view: DiffView::Changes,
            expanded: Vec::new(),
            full: Vec::new(),
            highlights: Vec::new(),
            evidence: false,
            inspector: None,
            operation: Default::default(),
            options: super::options::Options::new(window, cx),
            editors: Vec::new(),
            _task: Some(task),
            comparison: Fetch::Idle,
            actions: Fetch::Idle,
            refresh_options: false,
            window: window.window_handle(),
        });
    }
}

/// `SignalCard`: `bg-surface-1 p-2.5`, count and label on one baseline over
/// a `text-[0.65rem]` description.
fn signal(value: usize, label: &str, description: &str) -> impl IntoElement {
    div()
        .id(SharedString::from(format!("argo-signal:{label}")))
        .test_support()
        .aria_label(value.to_string())
        .flex_1()
        .flex_basis(px(0.))
        .min_w_0()
        .p(px(10.))
        .bg(Tokens::card())
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(6.))
                .child(ui::semibold(ui::text(value.to_string(), 16., 24.)))
                // `items-baseline` aligns the label's first line with the
                // count; GPUI aligns wrapped text by its last line.
                .child(ui::medium(ui::xs(label.to_owned())).min_w_0().mt(px(5.))),
        )
        .child(ui::muted(ui::text(description.to_owned(), 10.4, 14.)).mt(px(2.)))
}

/// `raw()` in `HealthAssessmentBadge.svelte`: strings as-is, other values as JSON.
pub(in crate::inspector) fn raw(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// The selected Argo CD connection as the Application operations see it.
pub(super) struct ArgoConnectionState {
    pub connected: bool,
    /// The reason the web's `argoOperationAvailability` gives when operations are unavailable.
    pub unavailable: Option<String>,
    /// An operation on this Application is still running.
    pub busy: bool,
    /// Terminating that operation has to wait too.
    pub terminate_busy: bool,
}

impl Inspector {
    /// The Argo CD tab of the open resource, with its connection and outcome panels.
    pub(in crate::inspector) fn argo_detail_tab(
        &self,
        detail: &ResourceDetail,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let application = detail
            .argo
            .as_ref()
            .and_then(|state| state.inspector.as_ref())
            .map(|snapshot| &snapshot.application);
        let recovery = application
            .and_then(super::observed::recovery_key)
            .and_then(|key| self.recovery_panel(&key, cx));
        argo_tab(
            detail,
            self.persisted.preferences.timestamp_timezone,
            self.argo_connection_panel(cx)
                .children(self.argo_outcome_panel(detail, cx))
                .children(recovery),
            ArgoConnectionState {
                connected: self.argo_detail_connection_id().is_some(),
                unavailable: self
                    .argo_detail_in_primary()
                    .then(|| self.argo_connection_unavailable())
                    .flatten(),
                busy: application.is_some_and(|app| self.argo_operation_busy(app)),
                terminate_busy: application.is_some_and(|app| self.argo_terminate_busy(app)),
            },
            &self.feedback.disclosure(),
            self,
            cx,
        )
    }
}

fn argo_tab(
    detail: &ResourceDetail,
    timezone: crate::preferences::TimestampTimezone,
    connection: Div,
    selected: ArgoConnectionState,
    disclosure: &Disclosure,
    inspector: &Inspector,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let Some(state) = detail.argo.as_ref() else {
        return div().into_any_element();
    };
    let summary = &detail.data.summary;
    let view = match &state.load {
        ArgoLoad::Ready(view) => Some(view.as_ref()),
        _ => None,
    };
    let loading = matches!(state.load, ArgoLoad::Loading);
    let indicator = inspector.loading.phase("argo-detail", loading);
    let assessment = &detail.opened_health;
    let health = view.map_or_else(
        || summary.status.clone().unwrap_or_else(|| "Unknown".into()),
        |view| view.health_status.clone(),
    );
    let sync = view.map_or_else(|| "Unknown".to_owned(), |view| view.sync_status.clone());
    let source = view.map_or("Kubernetes Application status".to_owned(), |view| {
        view.source.clone()
    });
    let scope_rows = [
        "Operation scope: Argo CD Application".to_owned(),
        format!(
            "Transport: {}",
            if view.is_some_and(|v| !v.kubernetes) {
                "Connected Argo CD API"
            } else {
                "Kubernetes API"
            }
        ),
        format!("Context: {}", summary.cluster),
        format!(
            "Namespace: {}",
            summary.namespace.as_deref().unwrap_or("cluster-scoped")
        ),
        format!("Kind: {}", summary.kind),
        format!("Resource: {}", summary.name),
    ];
    // The web's OperationScopeCard description. Its reason is the same text the web shows.
    let scope_description = match &selected.unavailable {
        Some(reason) => format!(
            "Unavailable, provider connection: {reason} These operations target the Argo CD Application, not a selected managed Kubernetes resource."
        ),
        None if view.is_some_and(|v| !v.kubernetes) => "Available. Connected Argo CD authorization is checked during operation review. These operations target the Argo CD Application, not a selected managed Kubernetes resource.".to_owned(),
        None => "Available. Kubernetes permission is checked during operation review. These operations target the Argo CD Application, not a selected managed Kubernetes resource.".to_owned(),
    };
    // `flex flex-wrap justify-between gap-3`: the scope card's long
    // description makes the left column wider than any pane, so the
    // operation buttons always wrap onto their own line.
    let header = div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(12.))
        .child(
            div()
                .w_full()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .child(ui::semibold(ui::heading(summary.name.clone(), 14., 20.)).truncate())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .h(px(20.))
                                .px(px(8.))
                                .child(ui::icon("circle-dot", 10., Tokens::primary()))
                                .child(ui::medium(ui::text(source, 10., 14.))),
                        ),
                )
                .child(div().mt(px(8.)).child(surface::health_badge(assessment)))
                .child(
                    div()
                        .id("argo-evidence")
                        .test_support()
                        .mt(px(8.))
                        .p(px(8.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(Tokens::border())
                        .bg(Tokens::evidence())
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(state) = this.argo_tab_state() {
                                state.evidence = !state.evidence;
                                cx.notify();
                            }
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(ui::icon(
                                    if state.evidence {
                                        "chevron-down"
                                    } else {
                                        "chevron-right"
                                    },
                                    12.,
                                    Tokens::foreground(),
                                ))
                                .child(ui::medium(ui::xs("Health evidence"))),
                        )
                        // `<ul class="mt-2 grid gap-1.5">`: a medium source label, then
                        // the raw value and reason (the web's em dash is UI text).
                        .when(state.evidence, |box_| {
                            box_.child(div().mt(px(8.)).flex().flex_col().gap(px(6.)).children(
                                assessment.evidence.iter().map(|evidence| {
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .child(ui::medium(ui::xs(format!(
                                            "{}:",
                                            health_source(std::slice::from_ref(&evidence.source))
                                        ))))
                                        .child(ui::muted(ui::xs(format!(
                                            " {} \u{2014} {}{}",
                                            raw(&evidence.raw),
                                            evidence.reason,
                                            if evidence.current {
                                                ""
                                            } else {
                                                " (historical)"
                                            }
                                        ))))
                                }),
                            ))
                        }),
                )
                .child(
                    div()
                        .id("argo-app-status")
                        .test_support()
                        .aria_label(format!("{} {health} {sync}", summary.name))
                        .mt(px(8.))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.))
                        .child(ui::muted(ui::xs("Raw Argo:")))
                        .child(ui::resource_fact(
                            ui::Tone::Neutral,
                            format!("Health {health}"),
                        ))
                        .child(ui::resource_fact(ui::Tone::Neutral, format!("Sync {sync}")))
                        .when_some(
                            view.and_then(|view| view.operation_state.clone()),
                            |row, state| row.child(surface::secondary_badge(state)),
                        ),
                )
                .child(
                    ui::muted(ui::text(
                        if indicator.shown() {
                            "Loading Application and managed resources…".to_owned()
                        } else if !indicator.ready() {
                            String::new()
                        } else {
                            format!(
                                "Revision {}",
                                view.map_or("Revision unavailable", |view| &view.resolved_revision)
                            )
                        },
                        12.,
                        19.5,
                    ))
                    .mt(px(4.)),
                )
                .child(
                    div()
                        .mt(px(12.))
                        .p(px(12.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(Tokens::border())
                        .bg(Tokens::evidence())
                        .font_family(MONO)
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .children(scope_rows.chunks(2).map(|pair| {
                            div().flex().gap(px(4.)).children(pair.iter().map(|row| {
                                div()
                                    .flex_1()
                                    .flex_basis(px(0.))
                                    .min_w_0()
                                    .child(row.clone())
                            }))
                        }))
                        .child(
                            ui::muted(ui::xs(scope_description.clone()))
                                .font_family(crate::theme::SANS)
                                .id("argo-operation-scope")
                                .test_support()
                                .aria_label(scope_description),
                        ),
                ),
        )
        .child(super::options::controls(
            state,
            loading || selected.busy,
            selected.unavailable.is_some(),
            &inspector.overlay_motion,
            cx,
        ))
        .children(super::observed::controls(
            state,
            loading || selected.busy,
            loading || selected.terminate_busy,
            selected.unavailable.as_deref(),
            cx,
        ));
    let counts = view.map_or_default(|view| view.counts);
    let signals = div()
        .mt(px(12.))
        .flex()
        .gap(px(1.))
        .overflow_hidden()
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::border())
        .child(signal(
            counts.needs_sync,
            "Out of sync",
            "Needs reconciliation",
        ))
        .child(signal(
            counts.needs_attention,
            "Needs attention",
            "Health is not settled",
        ))
        .child(signal(counts.prune, "Prune", "No longer in target"));
    let top = div()
        .overflow_hidden()
        .rounded(px(10.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::card())
        .shadow_sm()
        .child(div().p(px(12.)).child(header).child(signals));
    let mut column = div()
        .id("argo-tab")
        .test_support()
        .aria_label(view.map_or_else(String::new, |v| v.source.clone()))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(12.))
        .min_w_0()
        .child(top)
        .when(
            !matches!(state.operation, super::operations::Phase::Idle),
            |column| column.child(super::review_panel::panel(&state.operation, cx)),
        )
        .child(connection);
    if let ArgoLoad::Failed(error) = &state.load {
        column = column
            .child(Inspector::argo_snapshot_failure(
                error,
                selected.connected,
                disclosure,
                cx,
            ))
            .child(
                controls::button(Variant::Outline, 24., false)
                    .id("argo-snapshot-retry")
                    .test_support()
                    .child("Retry snapshot")
                    .on_click(cx.listener(|this, _, window, cx| this.reload_argo(window, cx))),
            );
    }
    if let Some(fallback) = state
        .inspector
        .as_ref()
        .and_then(|s| s.connected_fallback.as_ref())
    {
        column = column.child(surface::failed(
            "Connected Argo CD unavailable. Showing Kubernetes fallback.",
            fallback.failure.message.clone(),
        ));
    }
    if let Some(view) = view {
        column = column
            .children(view.conditions.iter().map(|(kind, message)| {
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .p(px(12.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(Palette::amber500(0.25))
                    .bg(Palette::amber500(0.05))
                    .child(ui::icon("triangle-alert", 14., Palette::amber400()).mt(px(2.)))
                    .child(
                        div()
                            .min_w_0()
                            .child(ui::medium(ui::xs(kind.clone())))
                            .child(ui::muted(ui::text(message.clone(), 12., 19.5)).mt(px(2.))),
                    )
            }))
            .child(navigator(view, state, cx))
            .children(state.focused_change().map(|change| {
                super::resource_actions::panel(state, change, !view.kubernetes, selected.busy, cx)
            }))
            .child(delivery(view, state, timezone));
    }
    if let Some(error) = state.comparison.failure() {
        column = column
            .child(surface::failed(
                "Resource comparison unavailable",
                error.to_owned(),
            ))
            .child(
                controls::button(Variant::Outline, 24., false)
                    .id("argo-comparison-retry")
                    .test_support()
                    .child("Retry comparison")
                    .on_click(cx.listener(|this, _, window, cx| {
                        let index = this.argo_tab_state().and_then(|s| s.focus);
                        this.focus_argo_resource(index, window, cx);
                    })),
            );
    }
    let failed = matches!(state.load, ArgoLoad::Failed(_));
    column
        .child(snapshot(
            view,
            state,
            failed,
            indicator,
            inspector.loading.reveal("argo-detail"),
            cx,
        ))
        .into_any_element()
}
