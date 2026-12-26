//! Resource browser, mirroring `ResourceBrowser.svelte` and
//! `ResourceBrowserTopBar.svelte`.

use super::detail::Detail;
use super::resource_filters::HealthFilter;
use super::watch_status::LiveStatus;
use super::{Inspector, Load, Page, sidebar};
use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui;
use gpui_kit::{AnyElement, Context, Div, SharedString, Window, div, prelude::*, px};

const SIDEBAR: f32 = 260.;

fn info_card(title: &str, detail: &str) -> Div {
    div()
        .min_w_0()
        .child(ui::semibold(ui::text(
            title.to_owned(),
            crate::design::tokens::LABEL,
            16.,
        )))
        .child(ui::muted(ui::text(
            detail.to_owned(),
            crate::design::tokens::LABEL,
            16.,
        )))
}

/// The web's `Empty` block that replaces the resource table (`ResourceBrowser.svelte`).
fn empty_state(title: &str, description: &str) -> AnyElement {
    div()
        .flex()
        .flex_1()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .min_h(px(crate::design::tokens::EMPTY_HEIGHT))
        .p(px(16.))
        .rounded(px(10.))
        .border_1()
        .border_dashed()
        .border_color(Tokens::border())
        .child(
            div()
                .id("empty-title")
                .test_support()
                .aria_label(title.to_owned())
                .child(ui::semibold(ui::sm(title.to_owned()))),
        )
        .child(
            div()
                .id("empty-description")
                .test_support()
                .aria_label(description.to_owned())
                .child(ui::muted(ui::xs(description.to_owned()))),
        )
        .into_any_element()
}

/// The page column's width: the main panel, less the detail pane when open.
pub(super) fn page_width(this: &Inspector, window: &Window) -> f32 {
    let main = main_width(window);
    if matches!(this.detail, Detail::Closed) || compact(window) {
        main
    } else {
        main * (1. - detail_share(this))
    }
}

/// The detail pane's visible width. `DetailPanelFrame.svelte` sizes the page
/// and the pane as non-shrinking percentages of the frame, so the `w-2` resize
/// handle between them overflows the frame and clips the pane by 8px.
///
/// Below the shell's `xl` breakpoint the pane covers the whole frame instead.
pub(super) fn detail_width(this: &Inspector, window: &Window) -> f32 {
    if compact(window) {
        return main_width(window);
    }
    main_width(window) * detail_share(this) - 8.
}

/// Whether the window is below the web shell's `xl` breakpoint, where the sidebar becomes a drawer.
pub(super) fn compact(window: &Window) -> bool {
    window.viewport_size().width < px(sidebar::COMPACT_WIDTH)
}

/// The main panel's inner width: the window less the shell's `p-2`, the
/// sidebar with its gap while it is in flow, and the panel's border.
pub(super) fn main_width(window: &Window) -> f32 {
    let sidebar = if compact(window) { 0. } else { SIDEBAR + 8. };
    f32::from(window.viewport_size().width) - 16. - sidebar - 2.
}

/// `DETAIL_PANEL_DEFAULT_SIZE` (40), or 30 on GitOps, where `WorkspaceShell.svelte`
/// passes its own default.
fn detail_default(page: Page) -> f32 {
    if page == Page::GitOps { 30. } else { 40. }
}

/// `DETAIL_PANEL_MIN_SIZE` (33), or 25 on GitOps (`WorkspaceShell.svelte`).
fn detail_min(page: Page) -> f32 {
    if page == Page::GitOps { 25. } else { 33. }
}

/// `100 - MAIN_PANEL_MIN_SIZE` from `detailPanelFrameModel.ts`.
const DETAIL_MAX: f32 = 70.;

/// `DETAIL_PANEL_RESIZE_STEP` from `detailPanelFrameModel.ts`.
const DETAIL_RESIZE_STEP: f32 = 2.;

/// The detail pane's percent of the frame.
pub(super) fn detail_percent(this: &Inspector) -> f32 {
    this.detail_size
        .unwrap_or_else(|| detail_default(this.page))
}

fn detail_share(this: &Inspector) -> f32 {
    detail_percent(this) / 100.
}

/// The two collapsible panels of the resources page.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Panel {
    Map,
    Table,
}

impl Inspector {
    /// The map is open unless the user collapsed it. Without a choice, it follows
    /// "Show ownership map by default".
    pub(super) fn map_is_open(&self) -> bool {
        self.map_open
            .unwrap_or(self.persisted.preferences.show_ownership_map_by_default)
    }

    pub(super) fn set_panel_open(&mut self, panel: Panel, open: bool) {
        match panel {
            Panel::Map => {
                self.map_open = Some(open);
                // The web unmounts `OwnershipMap.svelte` when it collapses, which
                // forgets the kind groups the user expanded.
                if !open {
                    self.map.expanded.clear();
                    self.rebuild_map();
                }
            }
            Panel::Table => self.table_open = open,
        }
    }

    /// Changes the page. The web's `DetailPanelFrame` resets its size whenever
    /// `sizeKey` changes between GitOps and everything else, so a size dragged on
    /// one never returns on the other.
    pub(super) fn set_page(&mut self, page: Page) {
        if (self.page == Page::GitOps) != (page == Page::GitOps) {
            self.detail_size = None;
        }
        if page != Page::Fleet {
            self.fleet.close();
        }
        self.request_view();
        self.page = page;
    }

    /// Sets the detail pane's percent, clamped as `clampDetailPanelSize` does.
    pub(super) fn set_detail_percent(&mut self, percent: f32) {
        let size = percent.clamp(detail_min(self.page), DETAIL_MAX);
        self.detail_size = Some(size);
    }

    /// `detailPanelSizeFromPointer`: the frame's right edge sits at the window's
    /// right padding and border, which `main_width` also assumes.
    pub(super) fn detail_percent_at(&self, window: &Window, x: f32) -> f32 {
        let width = main_width(window);
        if width <= 0. {
            return detail_default(self.page);
        }
        let right = f32::from(window.viewport_size().width) - 9.;
        (right - x) / width * 100.
    }

    /// `handleResizeKeydown`: Left widens the pane, Right narrows it, Home and End
    /// go to the limits. Returns whether the key resized the pane.
    pub(super) fn resize_detail_key(&mut self, key: &str) -> bool {
        let current = detail_percent(self);
        let next = match key {
            "left" => current + DETAIL_RESIZE_STEP,
            "right" => current - DETAIL_RESIZE_STEP,
            "home" => detail_min(self.page),
            "end" => DETAIL_MAX,
            _ => return false,
        };
        self.set_detail_percent(next);
        true
    }

    /// A panel's collapsed state: a 3rem strip with a restore button and the
    /// panel's name, as `ResourceBrowser.svelte` renders it.
    fn panel_strip(&self, panel: Panel, cx: &mut Context<Self>) -> AnyElement {
        let (label, icon, control) = match panel {
            Panel::Map => ("Map", "git-branch", "Show ownership map"),
            Panel::Table => ("Table", "table-2", "Show resource table"),
        };
        let show = move |this: &mut Self,
                         _: &gpui_kit::ClickEvent,
                         _: &mut Window,
                         cx: &mut Context<Self>| {
            this.set_panel_open(panel, true);
            cx.notify();
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .flex_none()
            .w(px(48.))
            .h_full()
            .min_h(px(400.))
            .overflow_hidden()
            .rounded(px(10.))
            .border_1()
            .border_color(Tokens::border())
            .bg(Tokens::card())
            .shadow_sm()
            .child(
                div()
                    .flex()
                    .w_full()
                    .justify_center()
                    .p(px(8.))
                    .border_b_1()
                    .border_color(Tokens::border())
                    .child(
                        ui::ghost_icon("panel-right-open", 28., 14.)
                            .id(SharedString::from(format!("panel-control:{control}")))
                            .test_support()
                            .aria_label(control)
                            .cursor_pointer()
                            .on_click(cx.listener(show)),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("panel-strip:{label}")))
                    .test_support()
                    .aria_label(control)
                    .flex()
                    .flex_col()
                    .flex_1()
                    .items_center()
                    .gap(px(8.))
                    .py(px(12.))
                    .cursor_pointer()
                    .text_color(Tokens::muted_foreground())
                    .hover(|strip| strip.bg(Tokens::muted()))
                    .child(ui::icon(icon, 16., Tokens::muted_foreground()))
                    .children(
                        label
                            .chars()
                            .map(|letter| ui::semibold(ui::xs(letter.to_string()))),
                    )
                    .on_click(cx.listener(show)),
            )
            .into_any_element()
    }

    /// Only the inspector changes the split direction. Collapsed panels
    /// retain a side strip regardless of the inspector.
    fn panels(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let map_open = self.map_is_open();
        let both = map_open && self.table_open;
        let stacked = both && !matches!(self.detail, Detail::Closed);
        let usage = stacked
            && self
                .map
                .cache
                .as_ref()
                .is_some_and(|view| !view.consumers.is_empty());
        let width = page_width(self, window) - 32.;
        let table_width = if both && !stacked {
            (width - 12.) * 0.58
        } else if !map_open {
            width - 60.
        } else {
            width
        };
        let panels = div()
            .absolute()
            .inset_0()
            .flex()
            .gap(px(12.))
            .when(stacked, |panels| panels.flex_col())
            .child(if map_open {
                div()
                    .min_w_0()
                    .flex_1()
                    .when(both, |map| map.flex_grow(42.))
                    .when(stacked, |map| {
                        map.min_h(px(if usage { 250. } else { 190. }))
                    })
                    .child(self.map_panel(window, cx))
                    .into_any_element()
            } else {
                self.panel_strip(Panel::Map, cx)
            })
            .child(if self.table_open {
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .when(both, |table| table.flex_grow(58.))
                    .when(stacked, |table| {
                        table.min_h(px(if usage { 348. } else { 408. }))
                    })
                    .child(self.table_panel(table_width, window, cx))
                    .into_any_element()
            } else {
                self.panel_strip(Panel::Table, cx)
            });
        // Only the minimum counts toward the page's height, never the table's rows, so a
        // page the session dock shortens scrolls to both panels.
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h(px(if stacked { 610. } else { 400. }))
            .child(panels)
            .into_any_element()
    }
}

impl Inspector {
    pub(super) fn section_width(&self, window: &Window) -> f32 {
        page_width(self, window) - 32. - 18.
    }

    fn top_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let health = &self.filters.summary;
        let has_filters = self.filters_active(cx);
        let extra_count = usize::from(self.filters.hide_historical_replicasets)
            + usize::from(
                self.gitops_page
                    .workspace
                    .as_ref()
                    .is_some_and(|app| app.filtered()),
            );
        let filters = super::surface::small_button(
            Some("sliders-horizontal"),
            if extra_count == 0 {
                "Filters".to_owned()
            } else {
                format!("Filters {extra_count}")
            },
        )
        .h(px(crate::design::tokens::CONTROL))
        .id("panel-control:Filters")
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label("Filters")
        .aria_expanded(self.filters.extras_open)
        .track_focus(&self.filters.extras_focus)
        .focus_visible(|style| style.border_color(Tokens::ring()))
        .when(extra_count > 0, |button| {
            button.aria_description(format!("Active filters: {extra_count}"))
        })
        .on_click(cx.listener(|this, _, _, cx| {
            this.filters.extras_open = !this.filters.extras_open;
            cx.notify();
        }));
        let selectors = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(self.namespace_picker(cx))
            .children(self.context_picker(cx))
            .child(self.kinds_picker(cx));
        let owners = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .children((!self.filters.owners.is_empty()).then(|| self.gitops_owner_select(cx)));
        let controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(selectors)
            .child(
                div()
                    .flex_grow(1.)
                    .flex_basis(px(144.))
                    .min_w_0()
                    .child(self.search_input()),
            )
            .when(!self.filters.owners.is_empty(), |row| row.child(owners))
            .child(filters)
            .when(has_filters, |row| row.child(self.clear_filters_button(cx)))
            .child(self.named_views_button(cx))
            .child(self.live_control(cx));
        let stats = [
            (HealthFilter::All, "Total", health.total, None),
            (
                HealthFilter::Healthy,
                "Healthy",
                health.healthy,
                Some(crate::design::tokens::SUCCESS),
            ),
            (
                HealthFilter::Attention,
                "Needs attention",
                health.attention,
                Some(crate::design::tokens::WARNING),
            ),
            (
                HealthFilter::Degraded,
                "Degraded",
                health.degraded,
                Some(crate::design::tokens::DANGER),
            ),
            (HealthFilter::Unknown, "Unknown", health.unknown, None),
            (
                HealthFilter::NotEvaluated,
                "Not evaluated",
                health.not_evaluated,
                None,
            ),
            (
                HealthFilter::Restarted,
                "Restart evidence",
                health.restart_evidence,
                None,
            ),
        ];
        let summary = div()
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .mt(px(8.))
            .pt(px(6.))
            .border_t_1()
            .border_color(Tokens::border())
            .children(
                stats
                    .into_iter()
                    .filter(|(filter, _, count, _)| {
                        *count > 0 || *filter == HealthFilter::All || *filter == self.filters.health
                    })
                    .map(|(filter, label, count, tone)| {
                        self.health_stat(
                            filter,
                            label,
                            count,
                            tone.map(|c| gpui_kit::rgb(c).into()),
                            cx,
                        )
                    }),
            );
        let extras = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(16.))
            .gap_y(px(4.))
            .mt(px(6.))
            .pt(px(6.))
            .border_t_1()
            .border_color(Tokens::border())
            .child(self.metrics_card())
            .child(info_card(
                "Custom Resources",
                self.custom_status().unwrap_or("available"),
            ))
            .child(self.historical_toggle(cx));
        div()
            .flex_none()
            .p(px(12.))
            .rounded(px(10.))
            .border_1()
            .border_color(Tokens::border())
            .bg(Tokens::card())
            .shadow_sm()
            .child(controls)
            .children(self.query_status(cx))
            .child(summary)
            .when(self.filters.extras_open, |bar| {
                bar.child(extras)
                    .child(self.query_presets(cx))
                    .children(self.application_resource_filters(cx))
            })
    }

    /// The web's empty states, checked before the load state. Without a cluster
    /// context the page shows only the empty state; a failed read still reports
    /// its error.
    fn no_cluster_context(&self) -> bool {
        self.scope.context.is_empty()
            && !matches!(self.page_load(), Load::Loading | Load::Failed(_))
    }

    /// Every kind is unchecked. The top bar stays so the kind picker can bring
    /// one back without resetting the scope.
    fn no_kinds(&self) -> bool {
        self.live.selected.is_none()
            && self
                .kind_selection
                .chosen
                .as_ref()
                .is_some_and(|chosen| chosen.is_empty())
    }

    pub(super) fn resources(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let freshness = self.notice_freshness();
        self.reset_hidden_diagnostic(&freshness);
        self.rebuild_map();
        self.sync_map_motion(window, cx);
        self.sync_map_edge_motion(freshness.map == Some(LiveStatus::Live), window, cx);
        self.sync_map_focus(window, cx);
        let loading = self
            .loading
            .phase("resources", matches!(self.page_load(), Load::Loading));
        let reveal = self.loading.reveal("resources");
        let body: AnyElement = if self.no_cluster_context() {
            empty_state(
                "No cluster context",
                "Select a workspace with a cluster context.",
            )
        } else if self.no_kinds() {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .gap(px(12.))
                .child(self.top_bar(cx))
                .children(self.named_view_notice(cx))
                .child(empty_state(
                    "No resource scope",
                    "Select at least one kind.",
                ))
                .into_any_element()
        } else if self.view_outside_workspace() {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .gap(px(12.))
                .child(self.top_bar(cx))
                .children(self.named_view_notice(cx))
                .child(
                    div()
                        .id("empty")
                        .test_support()
                        .flex()
                        .flex_1()
                        .flex_col()
                        .child(empty_state(
                            "No resource scope",
                            "No resources match current scope and filters.",
                        )),
                )
                .into_any_element()
        } else {
            match self.page_load() {
                Load::Loading | Load::Ready if !loading.ready() => div()
                    .flex()
                    .min_h(px(crate::design::tokens::EMPTY_HEIGHT))
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .when(loading.shown(), |slot| {
                        slot.child(ui::spinner(16., Tokens::muted_foreground()))
                            .child(
                                div()
                                    .id("resources-loading")
                                    .test_support()
                                    .aria_label("Loading resources")
                                    .child(ui::muted(ui::xs("Loading resources"))),
                            )
                    })
                    .into_any_element(),
                // The top bar stays so the Live menu's refresh can retry the read.
                Load::Failed(error) => div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(self.top_bar(cx))
                    .children(self.named_view_notice(cx))
                    .child(self.friendly_failure(
                        "load-error",
                        None,
                        error,
                        super::friendly_error::Context {
                            operation: Some(super::friendly_error::Operation::Resources),
                            fallback_title: Some("Failed to load resources"),
                            ..Default::default()
                        },
                        None,
                        cx,
                    ))
                    .into_any_element(),
                _ => {
                    let panels = self.panels(window, cx);
                    div()
                        .flex()
                        .flex_col()
                        .flex_grow(1.)
                        .flex_shrink_0()
                        .gap(px(12.))
                        .when_some(reveal, |body, opacity| body.opacity(opacity))
                        .child(self.top_bar(cx))
                        .children(self.named_view_notice(cx))
                        .children(self.live_notice(freshness, cx))
                        .children(self.contexts_waiting_notice())
                        .children(self.page_warnings().enumerate().map(|(index, warning)| {
                            div()
                                .id(("warning", index))
                                .test_support()
                                .role(gpui_kit::Role::Alert)
                                .aria_label(warning.clone())
                                .px(px(12.))
                                .py(px(8.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(Palette::amber500(0.3))
                                .text_color(Palette::amber300())
                                .child(ui::xs(warning.clone()))
                        }))
                        .child(panels)
                        .into_any_element()
                }
            }
        };
        div()
            .id("resources")
            .test_support()
            .flex()
            .flex_col()
            .flex_grow(1.)
            .flex_shrink_0()
            .p(px(16.))
            .gap(px(12.))
            .children(self.application_workspace_header(cx))
            .child(body)
    }
}
