//! Ownership map panel, mirroring `OwnershipMap.svelte`,
//! `OwnershipResourceNode.svelte` and `StandaloneKindGroupNode.svelte` as
//! xyflow draws them. GPUI has no element transforms, so every flow length
//! is multiplied by the zoom when the node is built.

mod cards;
mod consumers;
mod derived;
mod flow;
mod focus;
mod group_list;
mod groups;
mod links;
mod loaded;
mod motion;
mod paint;
mod pinch;
mod reads;
#[cfg(any(debug_assertions, feature = "topology-spike"))]
pub(super) mod spike;
mod viewport;
use derived::{PreparedMap, ViewInputs};
use paint::PreparedEdges;

use super::Inspector;
use super::resources::Panel;
use crate::model::SelectionIdentity;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::topology::{self, Viewport};
use crate::ui;
use gpui_kit::{
    AnyElement, Context, Div, FocusHandle, KeyDownEvent, Pixels, Point, SharedString,
    WeakFocusHandle, Window, div, prelude::*, px,
};
use kubecove_lib::models::{AppError, AppErrorKind, ResourceTopology};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::sync::Arc;

pub(super) enum TopologyLoad {
    Loading,
    Ready(Arc<ResourceTopology>),
    Failed(AppError),
}

type CachedEdges = (Rc<topology::View>, Rc<PreparedEdges>);

#[derive(Clone, Copy)]
enum Adjustment {
    Manual(Viewport),
    FitAll,
}

pub(super) struct MapState {
    pub topology: TopologyLoad,
    pub(super) read: reads::ReadState,
    /// What `topology` alone decides, while it is `Ready` (`loaded.rs`).
    index: Option<Arc<topology::Index>>,
    /// Element ids by topology node.
    node_ids: Arc<Vec<SharedString>>,
    pub(super) expanded: HashSet<String>,
    consumer_list: Option<SelectionIdentity>,
    consumer_focus: FocusHandle,
    warnings_open: bool,
    warnings_focus: FocusHandle,
    pub network: bool,
    /// The workspace context chosen in the "Map context" select (`map_context.rs`).
    pub(super) context: Option<String>,
    pub(super) context_open: bool,
    /// The select's trigger, a tab stop that keeps keyboard focus while the options are open.
    pub(super) context_trigger: gpui_kit::FocusHandle,
    /// The option the arrow keys highlight while the options are open.
    pub(super) context_highlight: Option<usize>,
    pub cache: Option<Rc<topology::View>>,
    edge_cache: RefCell<Option<CachedEdges>>,
    unselected_edge_cache: RefCell<Option<CachedEdges>>,
    /// The graph viewport's size, measured during prepaint.
    size: Rc<Cell<(f32, f32)>>,
    /// The graph viewport's origin in window coordinates, measured with its size.
    origin: Rc<Cell<(f32, f32)>>,
    /// A pan or zoom, kept while the fitted viewport it started from is current.
    adjusted: Option<(Viewport, Adjustment)>,
    /// The animated move from one fit to the next (`motion.rs`).
    motion: motion::Motion,
    /// The phases of the moving dashes and pulses (`flow.rs`).
    edge_clock: flow::EdgeClock,
    drag: Option<(Point<Pixels>, Viewport)>,
    pinch: pinch::PinchScale,
    /// Set once a press on the map moves past `NODE_CLICK_DISTANCE`. The node under
    /// the release then gets no click, so a pan does not select a node.
    pan_moved: bool,
    /// Focus follows node identity when selection reorders the graph.
    resource_focus: Vec<Option<FocusHandle>>,
    /// Group node handles by group kind.
    group_focus: HashMap<String, FocusHandle>,
    /// The window's focus at the last render. Focus moving onto a node pans
    /// that node into view.
    last_focus: Option<WeakFocusHandle>,
    /// The immutable view whose node focus handles are synchronized.
    focus_view: Weak<topology::View>,
    /// The zoom in, zoom out and fit controls, in Tab order.
    zoom_focus: Option<[FocusHandle; 4]>,
    grid: bool,
    /// Ownership, Network Flow and the full map preference.
    mode_focus: Option<[FocusHandle; 3]>,
    /// The "skip graph" link, a tab stop before the graph nodes.
    skip_link: Option<FocusHandle>,
    /// Where "skip graph" moves focus: the element right after the graph.
    pub skip_target: Option<FocusHandle>,
    /// The last built view and the inputs it was built from. Pan, zoom and
    /// hover redraw the map without changing them.
    built: RefCell<Option<(ViewInputs, Rc<topology::View>)>>,
    unselected_built: RefCell<Option<(ViewInputs, Rc<topology::View>)>>,
    prepared: RefCell<Option<PreparedMap>>,
    /// Set when the kind selection may have changed, so the next rebuild
    /// recomputes which nodes join as links.
    pub(super) links_stale: bool,
    /// Groups by namespace and workload, and the table filter one opens with.
    pub(super) groups: groups::GroupState,
}

impl MapState {
    pub fn new(cx: &mut gpui_kit::App) -> Self {
        Self {
            topology: TopologyLoad::Loading,
            read: Default::default(),
            index: None,
            node_ids: Arc::default(),
            expanded: HashSet::new(),
            consumer_list: None,
            consumer_focus: cx.focus_handle().tab_stop(true),
            warnings_open: false,
            warnings_focus: cx.focus_handle().tab_stop(true),
            network: false,
            context: None,
            context_open: false,
            context_trigger: {
                super::map_context::bind(cx);
                cx.focus_handle().tab_stop(true)
            },
            context_highlight: None,
            cache: None,
            edge_cache: RefCell::new(None),
            unselected_edge_cache: RefCell::new(None),
            size: Rc::default(),
            origin: Rc::default(),
            adjusted: None,
            motion: motion::Motion::default(),
            edge_clock: flow::EdgeClock::default(),
            drag: None,
            pinch: Default::default(),
            pan_moved: false,
            resource_focus: Vec::new(),
            group_focus: HashMap::new(),
            last_focus: None,
            focus_view: Weak::new(),
            zoom_focus: None,
            grid: true,
            mode_focus: None,
            skip_link: None,
            skip_target: None,
            built: RefCell::default(),
            unselected_built: RefCell::default(),
            prepared: RefCell::default(),
            links_stale: false,
            groups: Default::default(),
        }
    }
}

const ZOOM_STEP: f32 = 1.2;
/// The handle's 6px circle is centered on the card edge; edges meet its outer side.
const HANDLE_HALF: f32 = 3.;

impl Inspector {
    pub(super) fn map_panel(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _profile = crate::frame_profile::scope("map", "build");
        let topology = match &self.map.topology {
            TopologyLoad::Ready(topology) => Some(topology),
            _ => None,
        };
        let view = self.map.cache.clone();
        let edges = view.as_ref().map_or(0, |view| view.edges.len());
        let subtitle = match &view {
            Some(view) if view.focused => format!(
                "{} focused / {} nodes / {edges} edges",
                view.nodes.len() - view.header_count,
                view.topology_nodes
            ),
            _ => format!(
                "{} nodes / {edges} edges",
                view.as_ref().map_or(0, |view| view.topology_nodes)
            ),
        };
        let compact = self.section_width(window)
            < if self.table_open && self.detail.resource().is_none() {
                1440.
            } else {
                600.
            };
        let counts = if compact && view.as_ref().is_some_and(|view| view.focused) {
            subtitle
                .rsplit_once(" / ")
                .map_or(&subtitle[..], |(nodes, _)| nodes)
        } else {
            &subtitle
        };
        let warnings = topology.map_or(&[][..], |topology| &topology.warnings[..]);
        // Built before `segment` borrows `cx` for its click listeners.
        let context_select = self.map_context_select(cx);
        let mode_focus = self.map.mode_focus.clone();
        let full = self.persisted.preferences.show_full_topology_on_selection;
        let full_toggle = self.detail.resource().map(|_| {
            ui::outline_button()
                .id("panel-control:Keep full map visible during selection")
                .test_support()
                .role(gpui_kit::Role::Button)
                .aria_label("Keep full map visible during selection")
                .aria_description(if full { "pressed" } else { "unpressed" })
                .h(px(28.))
                .px(px(8.))
                .cursor_pointer()
                .when_some(mode_focus.as_ref(), |button, handles| {
                    button
                        .track_focus(&handles[2])
                        .focus_visible(|style| style.border_color(Tokens::ring()))
                })
                .when(full, |button| button.bg(Tokens::secondary()))
                .child(ui::medium(ui::xs("Full map")))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.persisted.preferences.show_full_topology_on_selection = !full;
                    this.save_preferences(cx);
                }))
        });
        let group_toggle = self.group_toggle(cx);
        let segment = |icon: &str, label: &'static str, active: bool| {
            let network = label == "Network Flow";
            let focus = mode_focus
                .as_ref()
                .map(|handles| handles[usize::from(network)].clone());
            div()
                .id(SharedString::from(format!("map-mode:{label}")))
                .test_support()
                .aria_label(label)
                .aria_selected(active)
                .cursor_pointer()
                .when_some(focus, |segment, focus| {
                    segment
                        .track_focus(&focus)
                        .focus_visible(|style| style.border_color(Tokens::ring()))
                })
                .on_click(
                    cx.listener(move |this, _, window, cx| this.set_map_mode(network, window, cx)),
                )
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        this.set_map_mode(network, window, cx);
                        cx.stop_propagation();
                    }
                }))
                .flex()
                .items_center()
                .gap(px(4.))
                .h(px(28.))
                .px(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(gpui_kit::transparent_black())
                .when(active, |segment| segment.bg(Tokens::secondary()))
                .child(ui::icon(icon, 14., Tokens::foreground()))
                .child(ui::medium(ui::xs(label.to_owned())))
        };
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .px(px(12.))
            .py(px(12.))
            .border_b_1()
            .border_color(Tokens::border())
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        ui::ghost_icon("panel-left-close", 28., 16.)
                            .id("panel-control:Collapse ownership map")
                            .test_support()
                            .aria_label("Collapse ownership map")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_panel_open(Panel::Map, false);
                                cx.notify();
                            })),
                    )
                    .when(!compact, |heading| {
                        heading.child(ui::icon(
                            if self.map.network {
                                "network"
                            } else {
                                "git-branch"
                            },
                            24.,
                            Tokens::foreground(),
                        ))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .child(
                                ui::semibold(ui::xs(if self.map.network {
                                    "Network Flow"
                                } else {
                                    "Ownership Map"
                                }))
                                .truncate(),
                            )
                            .child(
                                ui::muted(ui::text(
                                    counts.to_owned(),
                                    crate::design::tokens::LABEL,
                                    16.,
                                ))
                                .id("map-counts")
                                .test_support()
                                .aria_label(subtitle),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .flex_wrap()
                    .children(full_toggle)
                    .children(group_toggle)
                    .children(context_select)
                    .child(
                        div()
                            .flex()
                            .h(px(32.))
                            .p(px(2.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(Tokens::border())
                            .bg(Tokens::background())
                            .child(segment("git-branch", "Ownership", !self.map.network))
                            .child(segment("network", "Network Flow", self.map.network)),
                    )
                    .when(!warnings.is_empty(), |row| {
                        row.child(ui::outline_badge(warnings.len().to_string()))
                    }),
            );
        let centered = |content: Div| {
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(content)
        };
        let loading = self
            .loading
            .phase("map", matches!(self.map.topology, TopologyLoad::Loading));
        let group_list = loading.ready().then(|| self.group_list(cx)).flatten();
        let body: Vec<AnyElement> = match (&self.map.topology, &view) {
            // As in OwnershipMap.svelte, a held indicator precedes a failure.
            _ if !loading.ready() => {
                if loading.shown() {
                    vec![centered(ui::muted(ui::xs("Loading topology"))).id("map-loading").test_support().aria_label("Loading topology").into_any_element()]
                } else {
                    vec![centered(div()).into_any_element()]
                }
            }
            (TopologyLoad::Failed(error), _) => vec![
                div()
                    .p(px(12.))
                    .child(
                        div()
                            .id("map-error")
                            .test_support()
                            .aria_description(error.message.clone())
                            .role(gpui_kit::Role::Alert)
                            .aria_label(if error.kind == AppErrorKind::Forbidden {
                                "KubeCove does not have permission for this"
                            } else if self.map.network {
                                "Failed to load network flow"
                            } else {
                                "Failed to load ownership map"
                            })
                            .p(px(12.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(Tokens::destructive().opacity(0.4))
                            .child(ui::semibold(ui::xs(if error.kind == AppErrorKind::Forbidden { "KubeCove does not have permission for this" } else if self.map.network { "Failed to load network flow" } else { "Failed to load ownership map" })))
                            .child(ui::muted(ui::xs(error.message.clone()))),
                    )
                    .into_any_element(),
            ],
            (TopologyLoad::Ready(_), Some(_)) if self.map_draws_nothing() => Vec::new(),
            (TopologyLoad::Ready(_), Some(view)) if !view.nodes.is_empty() => {
                let mut body = vec![
                    div()
                        .flex()
                        .items_center()
                        .when(!self.map.skip_link.as_ref().is_some_and(|focus| focus.is_focused(window)), |hint| hint.h(px(0.)).overflow_hidden())
                        .child(ui::muted(ui::text("Drag to pan. Scroll to zoom. Tab to reach nodes or ",11.,16.)))
                        .child(
                            ui::text("skip graph", crate::design::tokens::LABEL, 16.)
                                .id("map-skip-graph")
                                .test_support()
                                .aria_label("skip graph")
                                .text_color(Tokens::primary())
                                .cursor_pointer()
                                .border_b_1()
                                .border_color(gpui_kit::transparent_black())
                                .when_some(self.map.skip_link.as_ref(), |link, focus| {
                                    link.track_focus(focus).focus_visible(|style| {
                                        style.border_color(Tokens::ring())
                                    })
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if let Some(target) = &this.map.skip_target {
                                        target.focus(window, cx);
                                    }
                                }))
                                .on_key_down(cx.listener(
                                    |this, event: &KeyDownEvent, window, cx| {
                                        if matches!(
                                            event.keystroke.key.as_str(),
                                            "enter" | "space"
                                        ) && let Some(target) = &this.map.skip_target
                                        {
                                            target.focus(window, cx);
                                            cx.stop_propagation();
                                        }
                                    },
                                )),
                        )
                        .child(ui::muted(ui::text(".", crate::design::tokens::LABEL, 16.)))
                        .into_any_element(),
                    self.map_viewport(view, window, cx),
                    // Focus target after the graph. Tab skips it, so only "skip graph" lands here.
                    match &self.map.skip_target {
                        Some(target) => div()
                            .id("map-graph-end")
                            .test_support()
                            .track_focus(target)
                            .into_any_element(),
                        None => div().into_any_element(),
                    },
                ];
                if !view.consumers.is_empty() {
                    body.push(self.map_consumers(view, cx));
                }
                if !warnings.is_empty() {
                    body.push(
                        div()
                            .flex()
                            .gap(px(8.))
                            .px(px(12.))
                            .py(px(4.))
                            .border_t_1()
                            .border_color(Tokens::border())
                            .child(
                                div()
                                    .id("panel-control:Topology warnings")
                                    .test_support()
                                    .role(gpui_kit::Role::Button)
                                    .aria_label(format!("Topology warnings ({})", warnings.len()))
                                    .aria_expanded(self.map.warnings_open)
                                    .track_focus(&self.map.warnings_focus)
                                    .focus_visible(|style| style.bg(Tokens::muted()))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .cursor_pointer()
                                    .child(ui::semibold(ui::text(
                                        format!("Topology warnings ({})", warnings.len()),
                                        11.,
                                        16.,
                                    )))
                                    .child(ui::icon(
                                        if self.map.warnings_open { "chevron-down" } else { "chevron-right" },
                                        12.,
                                        Tokens::muted_foreground(),
                                    ))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.map.warnings_open = !this.map.warnings_open;
                                        cx.notify();
                                    })),
                            )
                            .when(self.map.warnings_open, |row| row.child(
                                div()
                                    .min_w_0()
                                    .max_h(px(48.))
                                    .id("map-warnings")
                                    .overflow_y_scroll()
                                    .children(warnings.iter().enumerate().map(|(index, warning)| {
                                        ui::muted(ui::text(warning.clone(), crate::design::tokens::LABEL, 16.))
                                            .id(("map-warning", index))
                                            .test_support()
                                            .aria_label(warning.clone())
                                    })),
                            ))
                            .into_any_element(),
                    );
                }
                body
            }
            _ => vec![
                centered(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(4.))
                        .child(ui::medium(ui::sm(if self.map.network { "No network flow" } else { "No ownership graph" })).id("map-empty").test_support().aria_label(if self.map.network { "No network flow" } else { "No ownership graph" }))
                        .child(ui::muted(ui::xs(
                            if self.map.network { "No ingress, service, or pod traffic relationships were found in this scope." } else { "No workload ownership relationships were found in this scope." },
                        ))),
                )
                .into_any_element(),
            ],
        };
        ui::card()
            .size_full()
            .min_h_0()
            .shadow_sm()
            .child(header)
            .when_some(self.map.read.error.as_ref(), |panel, error| {
                panel.child(
                    ui::muted(ui::xs(format!(
                        "Map refresh failed. Showing last observed graph. {}",
                        error.message
                    )))
                    .id("map-refresh-error")
                    .test_support()
                    .role(gpui_kit::Role::Alert)
                    .aria_label("Map refresh failed. Showing last observed graph.")
                    .px(px(12.))
                    .py(px(8.)),
                )
            })
            .children(group_list)
            .children(body)
    }
}
