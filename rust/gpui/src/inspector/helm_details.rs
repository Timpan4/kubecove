//! The Helm release details card in `HelmView.svelte`, with the
//! `helmDetailsQuery` and `helmReconciliationQuery` reads from `HelmSurface.svelte`.

use super::delivery_ui as dui;
use super::helm_card::{self, alert, table};
use super::{Inspector, friendly_error::Operation, request::Query, surface};
use crate::gitops_surface::status_label;
use crate::helm;
use crate::targets::TestSupportExt;
use crate::theme::{HEADING, MONO, Tokens};
use crate::ui;
use gpui_kit::{Context, Div, FontWeight, SharedString, div, prelude::*, px};
use kubecove_lib::models::{HelmReleaseDetails, HelmReleaseReconciliation};
use std::time::{Duration, Instant};

/// The details read, with its YAML kept as shared text for rendering.
struct Details {
    data: HelmReleaseDetails,
    yaml: SharedString,
}

impl Details {
    fn new(data: HelmReleaseDetails) -> Box<Self> {
        let yaml = if data.yaml.is_empty() {
            "No YAML returned".into()
        } else {
            // The web's `<pre>` does not add a final empty line.
            data.yaml
                .strip_suffix('\n')
                .unwrap_or(&data.yaml)
                .to_owned()
                .into()
        };
        Box::new(Self { data, yaml })
    }
}

/// The selected release's two reads. Replacing the value drops, and so
/// cancels, both reads.
#[derive(Default)]
pub(super) struct HelmDetails {
    details: Query<Box<Details>>,
    /// When `details` last read successfully, for its stale time.
    details_read_at: Option<Instant>,
    /// Resources sorted by `sortHelmReconciliationResources` when read.
    reconciliation: Query<Box<HelmReleaseReconciliation>>,
    reconciliation_read_at: Option<Instant>,
    /// The opacity of the details and of the reconciliation table while each
    /// fades in after its indicator, observed during render.
    reveal: std::cell::Cell<[Option<f32>; 2]>,
}

impl HelmDetails {
    pub(super) fn cancel(&mut self) {
        self.details.cancel();
        self.reconciliation.cancel();
    }
}

/// Whether a read with no read in flight that last succeeded `at` is older
/// than its stale time.
fn stale<T>(query: &Query<T>, at: Option<Instant>, stale_time: Duration, now: Instant) -> bool {
    !query.fetching() && at.is_none_or(|at| now.duration_since(at) >= stale_time)
}

/// Starts a read in `query`; a failed first read shows pending again, as the
/// web's query without data does.
fn restart<T>(query: &mut Query<T>, read: gpui_kit::Task<()>) {
    query.clear_failure();
    query.clear_refresh_error();
    query.start(read);
}

impl Inspector {
    /// `list.select`: opens or closes the details card and reads the release.
    pub(super) fn select_helm_release(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        let page = &mut self.helm_page;
        page.details = HelmDetails::default();
        page.selected = index;
        self.refresh_helm_details(cx);
    }

    pub(super) fn refresh_helm_details(&mut self, cx: &mut Context<Self>) {
        self.sync_helm_release(cx);
        let page = &mut self.helm_page;
        let Some(release) = page
            .selected
            .and_then(|index| page.releases().get(index).cloned())
        else {
            cx.notify();
            return;
        };
        let now = cx.background_executor().now();
        let state = &page.details;
        // HelmSurface.svelte: details staleTime 15_000, reconciliation 30_000.
        let read_details = stale(
            &state.details,
            state.details_read_at,
            Duration::from_millis(15_000),
            now,
        );
        let read_reconciliation = stale(
            &state.reconciliation,
            state.reconciliation_read_at,
            Duration::from_millis(30_000),
            now,
        );
        if read_details {
            let backend = self.backend.clone();
            let release = release.clone();
            let read = crate::read_retry::read(cx.background_executor().clone(), move || {
                backend.helm_release(release.clone())
            });
            let task = cx.spawn(async move |this, cx| {
                let result = read.await;
                let _ = this.update(cx, |this, cx| {
                    let state = &mut this.helm_page.details;
                    if result.is_ok() {
                        state.details_read_at = Some(cx.background_executor().now());
                    }
                    state.details.settle(result.map(Details::new));
                    cx.notify();
                });
            });
            restart(&mut self.helm_page.details.details, task);
        }
        if read_reconciliation {
            let backend = self.backend.clone();
            let read = crate::read_retry::read(cx.background_executor().clone(), move || {
                backend.helm_reconciliation(release.clone())
            });
            let task = cx.spawn(async move |this, cx| {
                let result = read.await;
                let _ = this.update(cx, |this, cx| {
                    let state = &mut this.helm_page.details;
                    if result.is_ok() {
                        state.reconciliation_read_at = Some(cx.background_executor().now());
                    }
                    state.reconciliation.settle(result.map(|mut data| {
                        helm::sort_reconciliation(&mut data.resources);
                        Box::new(data)
                    }));
                    cx.notify();
                });
            });
            restart(&mut self.helm_page.details.reconciliation, task);
        }
        cx.notify();
    }

    /// The details card renders as a list item after the frame, so the page
    /// observes its loading phases during render.
    pub(super) fn observe_helm_details_loading(&self) {
        self.observe_helm_operations_loading();
        let details = &self.helm_page.details;
        if self.helm_page.selected.is_none() {
            details.reveal.set([None; 2]);
            return;
        }
        self.loading
            .phase("helm-details", details.details.pending());
        self.loading
            .phase("helm-reconciliation", details.reconciliation.pending());
        details.reveal.set([
            self.loading.reveal("helm-details"),
            self.loading.reveal("helm-reconciliation"),
        ]);
    }

    pub(super) fn helm_details_card(&self, cx: &mut Context<Self>) -> Div {
        let page = &self.helm_page;
        let Some(release) = page.selected.and_then(|index| page.releases().get(index)) else {
            return div();
        };
        let (namespace, name) = (release.namespace.clone(), release.name.clone());
        let header = div()
            .flex()
            .items_start()
            .justify_between()
            .gap(px(12.))
            .px(px(12.))
            .child(
                div()
                    .min_w_0()
                    .child(
                        ui::text(release.name.clone(), 14., 20.)
                            .font_family(HEADING)
                            .font_weight(FontWeight::MEDIUM)
                            .id("helm-details-title")
                            .test_support()
                            .aria_label(release.name.clone()),
                    )
                    .child({
                        let description = format!(
                            "{} / {}:{}",
                            release.namespace, release.storage_kind, release.storage_name
                        );
                        ui::muted(ui::text(
                            description.clone(),
                            crate::design::tokens::COMPACT,
                            19.5,
                        ))
                        .id("helm-details-description")
                        .test_support()
                        .aria_label(description)
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        surface::small_button(Some("external-link"), "View resources")
                            .id("helm-details-resources")
                            .test_support()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_helm_resources(
                                    namespace.clone(),
                                    name.clone(),
                                    window,
                                    cx,
                                )
                            })),
                    )
                    .child(
                        ui::ghost_icon("x", 28., 14.)
                            .id("helm-close")
                            .test_support()
                            .aria_label("Close Helm details")
                            .cursor_pointer()
                            .on_click(
                                cx.listener(|this, _, _, cx| this.select_helm_release(None, cx)),
                            ),
                    ),
            );
        let phase = self
            .loading
            .phase("helm-details", page.details.details.pending());
        let content = match page.details.details.settled() {
            // HelmView.svelte checks the loading state first.
            _ if phase.shown() => pending("Loading Helm release details..."),
            _ if !phase.ready() => div(),
            None => div(),
            Some(Err(error)) => div().child(self.page_read_failure(
                "Helm details unavailable",
                error,
                Operation::Details,
                cx,
            )),
            Some(Ok(details)) => self.helm_details_body(details, cx),
        }
        .when_some(page.details.reveal.get()[0], |content, opacity| {
            content.opacity(opacity)
        })
        .children(
            [
                page.details.details.refresh_error(),
                page.details.reconciliation.refresh_error(),
            ]
            .into_iter()
            .flatten()
            .map(|error| {
                self.page_read_failure("Helm refresh failed", error, Operation::Details, cx)
            }),
        );
        div().child(
            div()
                .id("helm-release-details")
                .test_support()
                .flex()
                .flex_col()
                .gap(px(12.))
                .py(px(12.))
                .rounded(px(10.))
                .border_1()
                .border_color(Tokens::border())
                .bg(Tokens::card())
                .child(header)
                .child(
                    div()
                        .px(px(12.))
                        .child(self.helm_release_operations(release, cx)),
                )
                .child(div().px(px(12.)).child(content)),
        )
    }

    fn helm_details_body(&self, details: &Details, cx: &mut Context<Self>) -> Div {
        let page = &self.helm_page;
        let summary = &details.data.summary;
        let values = &details.data.values_summary;
        let manifest = &details.data.manifest_summary;
        // `lg:grid-cols-[minmax(0,0.8fr)_minmax(0,1.2fr)]`: the viewport `lg` breakpoint.
        let columns = page.details_columns;
        let width = page.layout.grid.max(0.)
            + if page.layout.rail_beside {
                dui::RAIL + 16.
            } else {
                0.
            };
        let inner = width - 24. - 2.;
        let left = if columns { (inner - 16.) * 0.4 } else { inner };
        let dash = |value: Option<String>| value.unwrap_or_else(|| "-".into());
        let facts = [
            ("Chart", dash(summary.chart.clone())),
            ("App version", dash(summary.app_version.clone())),
            (
                "Revision",
                dash(summary.revision.map(|revision| revision.to_string())),
            ),
            (
                "Status",
                status_label(summary.status.as_deref().unwrap_or("unknown")),
            ),
            (
                "Updated",
                summary
                    .updated_at
                    .as_ref()
                    .map_or("\u{2014}".to_owned(), |_| summary.age.clone()),
            ),
            (
                "Values",
                if values.has_values {
                    format!("{} values", values.value_count)
                } else {
                    "No values".into()
                },
            ),
        ];
        let label = |text: &str| ui::muted(ui::xs(text.to_uppercase()));
        let manifest_rows = manifest
            .resources
            .iter()
            .map(|resource| {
                [
                    &resource.kind,
                    &resource.namespace,
                    &resource.name,
                    &resource.api_version,
                ]
                .map(|value| ui::sm(value.clone().unwrap_or_else(|| "-".into())).truncate())
                .into()
            })
            .collect();
        let left_column = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .min_w_0()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .children(facts.chunks(2).map(|pair| {
                        div()
                            .flex()
                            .gap(px(8.))
                            .children(pair.iter().map(|(name, value)| {
                                div()
                                    .flex_1()
                                    .flex_basis(px(0.))
                                    .min_w_0()
                                    .child(label(name))
                                    .child(ui::medium(ui::sm(value.clone())).truncate())
                            }))
                    })),
            )
            .child(
                div().child(label("Top-level values").mb(px(8.))).child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(4.))
                        .when(values.top_level_keys.is_empty(), |row| {
                            row.child(ui::muted(ui::sm("None decoded")))
                        })
                        .children(
                            values
                                .top_level_keys
                                .iter()
                                .map(|key| ui::resource_fact(ui::Tone::Neutral, key.clone())),
                        ),
                ),
            )
            .child(
                div()
                    .child(
                        label(&format!("Manifest resources ({})", manifest.resource_count))
                            .mb(px(8.)),
                    )
                    .child(
                        div()
                            .p(px(12.))
                            .rounded(px(10.))
                            .border_1()
                            .border_color(Tokens::border())
                            .bg(Tokens::card())
                            .overflow_hidden()
                            .child(table(
                                &["Kind", "Namespace", "Name", "API"],
                                manifest_rows,
                                "No manifest resources decoded",
                                448.,
                                left - 26.,
                            )),
                    )
                    .when(manifest.truncated, |block| {
                        block.child(
                            ui::muted(ui::xs("Manifest list truncated by backend.")).mt(px(8.)),
                        )
                    }),
            )
            .child(self.helm_reconciliation(left, cx));
        let yaml = div()
            .min_w_0()
            .flex_1()
            .child(label("Rendered YAML").mb(px(8.)))
            .child(
                div()
                    .id("helm-yaml")
                    .max_h(px(320.))
                    .overflow_scroll()
                    .p(px(12.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(Tokens::border())
                    .bg(Tokens::muted().opacity(0.3))
                    .font_family(MONO)
                    .text_size(px(12.))
                    .line_height(px(19.5))
                    .whitespace_nowrap()
                    .child(details.yaml.clone()),
            );
        if columns {
            div()
                .flex()
                .gap(px(16.))
                .child(left_column.w(px(left)).flex_none())
                .child(yaml)
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(left_column)
                .child(yaml)
        }
    }

    fn helm_reconciliation(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let state = &self.helm_page.details.reconciliation;
        let phase = self.loading.phase("helm-reconciliation", state.pending());
        let totals = match state.settled() {
            Some(Ok(data)) if phase.ready() => Some(format!(
                "{} tracked, {} missing, {} label-only",
                data.totals.tracked, data.totals.missing, data.totals.label_only
            )),
            _ => None,
        };
        let heading = div()
            .mb(px(8.))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(ui::muted(ui::xs("RECONCILIATION")))
            .when_some(totals, |row, totals| {
                row.child(
                    ui::muted(ui::xs(totals.clone()))
                        .id("helm-details-totals")
                        .test_support()
                        .aria_label(totals),
                )
            });
        let body = match state.settled() {
            _ if phase.shown() => pending("Loading reconciliation..."),
            _ if !phase.ready() => div(),
            None => div(),
            Some(Err(error)) => div().child(self.partial_read_failure(
                "Helm reconciliation unavailable",
                error,
                Operation::Resources,
                cx,
            )),
            Some(Ok(data)) => {
                let rows = data
                    .resources
                    .iter()
                    .map(|resource| {
                        let tone = helm::reconciliation_tone(resource.status);
                        vec![
                            ui::xs(helm::resource_label(resource)).truncate(),
                            ui::xs(resource.namespace.clone().unwrap_or_else(|| "-".into()))
                                .truncate(),
                            div().flex().child(helm_card::status_badge(
                                tone,
                                helm::reconciliation_label(resource.status),
                            )),
                            ui::xs(helm::reconciliation_source(resource)).truncate(),
                            ui::xs(resource.status_message.clone()).truncate(),
                        ]
                    })
                    .collect();
                div()
                    .when(!data.warnings.is_empty(), |body| {
                        body.child(alert("Reconciliation notes", &data.warnings).mb(px(12.)))
                    })
                    .child(
                        div()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(Tokens::border())
                            .overflow_hidden()
                            .child(table(
                                &["Resource", "Namespace", "Status", "Source", "Message"],
                                rows,
                                "No manifest or explicit Helm-labeled live resources were found.",
                                760.,
                                width - 2.,
                            )),
                    )
            }
        };
        let reveal = self.helm_page.details.reveal.get()[1];
        div()
            .child(heading)
            .child(body.when_some(reveal, |body, opacity| body.opacity(opacity)))
    }
}

/// `inline-flex items-center gap-2 text-sm text-muted-foreground` with a `Spinner`.
fn pending(label: &str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(ui::spinner(16., Tokens::muted_foreground()))
        .child(
            ui::muted(ui::sm(label.to_owned()))
                .id(SharedString::from(format!("helm-pending:{label}")))
                .test_support()
                .aria_label(label.to_owned()),
        )
}
