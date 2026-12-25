//! Pan, zoom, viewport culling and node focus for `OwnershipMap.svelte`.
use super::cards::{group_card, resource_card, selection_ring};
use super::paint::{PreparedEdges, edge_bounds};
use super::{Adjustment, Inspector, ZOOM_STEP};
use crate::targets::TestSupportExt;
use crate::{
    theme::Tokens,
    topology::{self, FlowItem, MAX_ZOOM, MIN_ZOOM, Viewport},
    ui,
};
use gpui_kit::{
    AnyElement, Context, FocusHandle, KeyDownEvent, MouseButton, SharedString, Window, canvas, div,
    prelude::*, px,
};
use std::rc::Rc;
// Selection ring plus the shadow spread retained by the frame optimization.
const CULL_MARGIN: f32 = 2. + 3. * 10.;
/// xyflow's node click distance, `nodeClickDistance = 1` in
/// `node_modules/@xyflow/svelte/dist/lib/container/SvelteFlow/SvelteFlow.svelte`.
/// A press that moves farther than this is a pan, not a click.
pub(super) const NODE_CLICK_DISTANCE: f32 = 1.;
/// Zoom per pixel of wheel delta, from `wheelDelta` in
/// `node_modules/@xyflow/system/dist/esm/index.js`: `-deltaY * 0.002`, applied as `2 ** delta`
/// by d3-zoom. A wheel reports positive `delta.y` when it turns up, so the sign is kept.
pub(super) const WHEEL_PIXEL_RATE: f32 = 0.002;
/// The same `wheelDelta` branch for `deltaMode === 1`, where the delta counts lines.
pub(super) const WHEEL_LINE_RATE: f32 = 0.05;
/// The same `wheelDelta` factor for Ctrl with the wheel on macOS.
pub(super) const MAC_CTRL_WHEEL_FACTOR: f32 = 10.;
/// `OwnershipMap.svelte`: graphs below this many nodes and edges stay fully
/// mounted so Tab reaches offscreen nodes. Larger graphs render visible nodes only.
const VISIBLE_ELEMENT_RENDER_THRESHOLD: usize = 120;

/// `onlyRenderVisibleElements`: whether the graph is large enough to draw only what is visible.
pub(super) fn culls(view: &topology::View) -> bool {
    view.nodes.len() + view.edges.len() >= VISIBLE_ELEMENT_RENDER_THRESHOLD
}

pub(super) fn node_id(item: &FlowItem, map: &super::MapState) -> SharedString {
    match item {
        FlowItem::Resource(index) => map.node_ids[*index].clone(),
        FlowItem::Group { kind, .. } => format!("map-group:{kind}").into(),
    }
}

/// The zoom controls' actions, run by a click or by Enter or Space while focused.
#[derive(Clone, Copy)]
enum ControlAction {
    ZoomIn,
    ZoomOut,
    Fit,
    Grid,
}

/// A zoom control: a focusable button labeled as xyflow labels its controls.
/// A disabled control leaves Tab order, as a disabled `<button>` does on the web.
/// One that is disabled while it holds focus keeps it, so Tab goes on from there.
fn zoom_control(
    window: &Window,
    cx: &mut Context<Inspector>,
    action: ControlAction,
    (id, label, icon): (&'static str, &'static str, &'static str),
    last: bool,
    focus: Option<&FocusHandle>,
    disabled: bool,
) -> impl IntoElement {
    let button = div()
        .id(id)
        .test_support()
        .aria_label(label)
        .role(gpui_kit::Role::Button)
        .flex()
        .items_center()
        .justify_center()
        .size(px(26.))
        .when(!disabled, |button| button.cursor_pointer())
        .when(disabled, |button| button.opacity(0.5))
        .when(!last, |button| {
            button.border_r_1().border_color(Tokens::border())
        })
        .hover(|button| button.bg(Tokens::muted()))
        .child(ui::icon(icon, 12., Tokens::muted_foreground()));
    let button = match focus {
        Some(focus) if !disabled || focus.is_focused(window) => button
            .track_focus(&focus.clone().tab_stop(!disabled))
            .focus_visible(|style| style.bg(Tokens::muted())),
        _ => button,
    };
    // A click focuses the control, as a `<button>` does on the web.
    let clicked_focus = focus.filter(|_| !disabled).cloned();
    button
        .on_click(
            cx.listener(move |this, event: &gpui_kit::ClickEvent, window, cx| {
                // The key handler owns Enter and Space, which GPUI also reports as a click.
                if event.is_keyboard() {
                    return;
                }
                if let Some(focus) = &clicked_focus {
                    focus.focus(window, cx);
                }
                this.run_control(action, cx);
            }),
        )
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                this.run_control(action, cx);
                cx.stop_propagation();
            }
        }))
}

impl Inspector {
    fn run_control(&mut self, action: ControlAction, cx: &mut Context<Self>) {
        match action {
            ControlAction::ZoomIn => self.zoom_map(ZOOM_STEP, cx),
            ControlAction::ZoomOut => self.zoom_map(1. / ZOOM_STEP, cx),
            ControlAction::Grid => {
                self.map.grid = !self.map.grid;
                cx.notify();
            }
            ControlAction::Fit => {
                // xyflow's `fitView` without a duration jumps to the fit.
                self.map.adjusted = self
                    .map
                    .cache
                    .as_ref()
                    .and_then(|view| self.map_viewports(view).0)
                    .map(|fit| (fit, Adjustment::FitAll));
                self.map.motion.stop();
                cx.notify();
            }
        }
    }

    /// Zooms about the viewport's center, as `zoomIn` and `zoomOut` do.
    fn zoom_map(&mut self, factor: f32, cx: &mut Context<Self>) {
        let (width, height) = self.map.size.get();
        self.zoom_map_about(factor, (width / 2., height / 2.), cx);
    }

    /// Zooms by `factor` about `anchor`, a point in viewport coordinates, so the graph
    /// point under it stays under it. d3-zoom's `scaleBy` does the same.
    fn zoom_map_about(&mut self, factor: f32, anchor: (f32, f32), cx: &mut Context<Self>) {
        let Some(view) = self.map.cache.clone() else {
            return;
        };
        let (Some(fit), Some(current)) = self.map_viewports(&view) else {
            return;
        };
        let zoom = Viewport::clamp_zoom(current.zoom * factor);
        let (anchor_x, anchor_y) = anchor;
        let ratio = zoom / current.zoom;
        self.map.adjusted = Some((
            fit,
            Adjustment::Manual(Viewport {
                x: anchor_x - (anchor_x - current.x) * ratio,
                y: anchor_y - (anchor_y - current.y) * ratio,
                zoom,
            }),
        ));
        cx.notify();
    }

    /// `autoPanOnNodeFocus`: a node that focus reaches while outside the viewport
    /// is centered at the current zoom. Nodes that overlap the viewport stay put.
    /// Runs before the page renders, so the render shows the new viewport.
    pub(super) fn pan_map_node_into_view(&mut self, target: &super::focus::NodeTarget) {
        let Some(view) = self.map.cache.clone() else {
            return;
        };
        let Some(node) = view.nodes.iter().find(|node| target.matches(&node.item)) else {
            return;
        };
        let (width, height) = self.map.size.get();
        let (Some(fit), Some(current)) = self.map_viewports(&view) else {
            return;
        };
        // During a transition, judge by its target: the web judges before the
        // selection re-lays out the graph, and this runs after.
        let seen = self.map.motion.target().unwrap_or(current);
        let left = node.x * seen.zoom + seen.x;
        let right = (node.x + node.width) * seen.zoom + seen.x;
        let top = node.y * seen.zoom + seen.y;
        let bottom = (node.y + node.height) * seen.zoom + seen.y;
        if left <= width && right >= 0. && top <= height && bottom >= 0. {
            return;
        }
        let zoom = current.zoom;
        let (center_x, center_y) = (node.x + node.width / 2., node.y + node.height / 2.);
        self.map.adjusted = Some((
            fit,
            Adjustment::Manual(Viewport {
                x: width / 2. - center_x * zoom,
                y: height / 2. - center_y * zoom,
                zoom,
            }),
        ));
    }

    /// Whether a flow-space box `(left, top, right, bottom)` is drawn. Graphs
    /// at `VISIBLE_ELEMENT_RENDER_THRESHOLD` or above draw only boxes that reach
    /// the visible area.
    fn map_cull(
        &self,
        view: &topology::View,
        viewport: Option<Viewport>,
    ) -> impl Fn((f32, f32, f32, f32)) -> bool + use<> {
        let (width, height) = self.map.size.get();
        let cull = viewport.filter(|_| culls(view)).map(|viewport| {
            let flow = |screen: f32, offset: f32| (screen - offset) / viewport.zoom;
            (
                flow(0., viewport.x) - CULL_MARGIN,
                flow(0., viewport.y) - CULL_MARGIN,
                flow(width, viewport.x) + CULL_MARGIN,
                flow(height, viewport.y) + CULL_MARGIN,
            )
        });
        move |(left, top, right, bottom)| {
            cull.is_none_or(|(min_x, min_y, max_x, max_y)| {
                right >= min_x && left <= max_x && bottom >= min_y && top <= max_y
            })
        }
    }

    /// Whether the map draws the edge from the topology node `source` to
    /// `target`. Edges are painted, not elements, so UI tests ask here.
    #[doc(hidden)]
    pub fn map_draws_edge(&self, source: &str, target: &str) -> bool {
        let (Some(view), super::TopologyLoad::Ready(topology)) =
            (&self.map.cache, &self.map.topology)
        else {
            return false;
        };
        let id = |index: usize| match &view.nodes[index].item {
            FlowItem::Resource(node) => Some(topology.nodes[*node].id.as_str()),
            FlowItem::Group { .. } => None,
        };
        let shown = self.map_cull(view, self.map_viewports(view).1);
        view.edges.iter().any(|edge| {
            id(edge.source) == Some(source)
                && id(edge.target) == Some(target)
                && shown(edge_bounds(
                    &view.nodes[edge.source],
                    &view.nodes[edge.target],
                ))
        })
    }

    pub(super) fn map_viewport(
        &self,
        view: &Rc<topology::View>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let super::TopologyLoad::Ready(topology) = &self.map.topology else {
            return div().into_any_element();
        };
        let (fit, viewport) = self.map_viewports(view);
        self.map.motion.shown.set(viewport);
        let shown = self.map_cull(view, viewport);
        let size = self.map.size.clone();
        let origin = self.map.origin.clone();
        let entity = cx.entity_id();
        let cache = if view.focused {
            &self.map.edge_cache
        } else {
            &self.map.unselected_edge_cache
        };
        let mut edge_cache = cache.borrow_mut();
        if edge_cache
            .as_ref()
            .is_none_or(|(cached, _)| !Rc::ptr_eq(cached, view))
        {
            *edge_cache = Some((view.clone(), Rc::new(PreparedEdges::new(view))));
        }
        let edges = edge_cache
            .as_ref()
            .expect("edge cache initialized")
            .1
            .clone();
        drop(edge_cache);
        let visible = edges.visible(view, viewport, size.get(), shown);
        let paint = visible.clone();
        let motion = self.map.edge_clock.motion();
        // Only a small map has edge motion, so this lists few edges.
        let has_pulse = motion.is_some_and(|motion| motion.pulse.is_some());
        let pulsing: Vec<usize> = if has_pulse {
            visible
                .edges
                .iter()
                .copied()
                .filter(|&edge| super::flow::pulses(&view.edges[edge], view, topology))
                .collect()
        } else {
            Vec::new()
        };
        let grid = self.map.grid;
        let branches = view.clone();
        let edge_layer = canvas(
            move |bounds, window, _| {
                measure_canvas(&origin, &size, bounds, window, entity);
            },
            move |bounds, (), window, _| {
                if let Some(viewport) = viewport {
                    if grid {
                        super::paint::grid(bounds, viewport, window);
                    }
                    super::paint::dividers(bounds, viewport, &branches, window);
                    super::paint::references(bounds, viewport, &branches, motion, window);
                    edges.paint(
                        bounds.origin,
                        &paint.edges,
                        &pulsing,
                        viewport,
                        motion,
                        window,
                    );
                }
            },
        )
        .absolute()
        .size_full();
        let nodes: Vec<AnyElement> = viewport.map_or_default(|viewport| {
            let z = viewport.zoom;
            visible
                .nodes
                .iter()
                .map(|&index| {
                    let node = &view.nodes[index];
                    let content = match &node.item {
                        FlowItem::Resource(index) => {
                            let resource = &topology.nodes[*index];
                            resource_card(
                                node,
                                resource,
                                z,
                                self.map.network,
                                self.resource_metric(&resource.summary),
                            )
                            .into_any_element()
                        }
                        FlowItem::Group {
                            kind,
                            members,
                            expanded,
                            section_count,
                        } => {
                            if let Some(count) = section_count {
                                super::cards::section_card(kind, *count, *expanded, z)
                                    .into_any_element()
                            } else {
                                group_card(kind, members.len(), *expanded, node.dimmed, z)
                                    .into_any_element()
                            }
                        }
                    };
                    let id = node_id(&node.item, &self.map);
                    let focus = self.map.node_focus(&node.item);
                    let keyboard_focused = window.last_input_was_keyboard()
                        && focus.is_some_and(|focus| focus.is_focused(window));
                    div()
                        .id(id.clone())
                        .test_support()
                        .aria_selected(node.selected)
                        .absolute()
                        .left(px(node.x * z + viewport.x))
                        .top(px(node.y * z + viewport.y))
                        .w(px(node.width * z))
                        .h(px(node.height * z))
                        .cursor_pointer()
                        .when_some(focus, |item, focus| item.track_focus(focus))
                        .children(selection_ring(
                            node,
                            keyboard_focused,
                            z,
                            view.reference_stops.len() > 1,
                        ))
                        .child(content)
                        .on_click(cx.listener(
                            move |this, event: &gpui_kit::ClickEvent, window, cx| {
                                // The release of a pan lands on the node that moved under the
                                // pointer, and the key handler owns Enter and Space.
                                if !this.map.pan_moved && !event.is_keyboard() {
                                    this.activate_map_node(index, window, cx);
                                }
                            },
                        ))
                        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                this.activate_map_node(index, window, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .into_any_element()
                })
                .collect()
        });
        let zoom_focus = self.map.zoom_focus.as_ref();
        let focus_at = |index: usize| zoom_focus.map(|handles| &handles[index]);
        div()
            .id("map-viewport")
            .test_support()
            // The zoom in use, to two decimals, as the parity driver reads it.
            .aria_value(
                viewport.map_or_else(String::new, |viewport| format!("{:.2}", viewport.zoom)),
            )
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(edge_layer)
            .children(nodes)
            .child(
                div()
                    .absolute()
                    .top(px(15.))
                    .left(px(15.))
                    .flex()
                    .overflow_hidden()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(Tokens::border())
                    .bg(Tokens::card().opacity(0.92))
                    .child(zoom_control(
                        window,
                        cx,
                        ControlAction::ZoomIn,
                        ("map-zoom-in", "Zoom In", "plus"),
                        false,
                        focus_at(0),
                        viewport.is_some_and(|viewport| viewport.zoom >= MAX_ZOOM),
                    ))
                    .child(zoom_control(
                        window,
                        cx,
                        ControlAction::ZoomOut,
                        ("map-zoom-out", "Zoom Out", "minus"),
                        false,
                        focus_at(1),
                        viewport.is_some_and(|viewport| viewport.zoom <= MIN_ZOOM),
                    ))
                    .child(zoom_control(
                        window,
                        cx,
                        ControlAction::Fit,
                        ("map-fit", "Fit View", "scan"),
                        false,
                        focus_at(2),
                        false,
                    ))
                    .child(zoom_control(
                        window,
                        cx,
                        ControlAction::Grid,
                        (
                            "map-grid",
                            if grid { "Hide grid" } else { "Show grid" },
                            "map-grid",
                        ),
                        true,
                        focus_at(3),
                        false,
                    )),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui_kit::MouseDownEvent, _, _| {
                    this.map.drag = viewport.map(|viewport| (event.position, viewport));
                    this.map.pan_moved = false;
                    // d3-zoom's `mousedown` interrupts a transition where it is.
                    if let (Some(fit), Some(viewport)) = (fit, viewport)
                        && this.map.motion.running()
                    {
                        this.map.adjusted = Some((fit, Adjustment::Manual(viewport)));
                    }
                }),
            )
            .on_mouse_move(
                cx.listener(move |this, event: &gpui_kit::MouseMoveEvent, _, cx| {
                    let (Some((start, base)), Some(fit)) = (this.map.drag, fit) else {
                        return;
                    };
                    if !event.dragging() {
                        this.map.drag = None;
                        return;
                    }
                    let delta = event.position - start;
                    let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
                    if dx * dx + dy * dy > NODE_CLICK_DISTANCE * NODE_CLICK_DISTANCE {
                        this.map.pan_moved = true;
                    }
                    this.map.adjusted = Some((
                        fit,
                        Adjustment::Manual(Viewport {
                            x: base.x + dx,
                            y: base.y + dy,
                            zoom: base.zoom,
                        }),
                    ));
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.map.drag = None),
            )
            .on_scroll(
                cx.listener(move |this, event: &gpui_kit::ScrollEvent, _, cx| {
                    // A wheel turn up reports positive `delta.y`, the opposite sign of the web's `deltaY`.
                    let (delta, rate) = match event.delta {
                        gpui_kit::ScrollDelta::Pixels(delta) => {
                            (f32::from(delta.y), WHEEL_PIXEL_RATE)
                        }
                        gpui_kit::ScrollDelta::Lines(delta) => (delta.y, WHEEL_LINE_RATE),
                    };
                    let factor = if cfg!(target_os = "macos") && event.modifiers.control {
                        MAC_CTRL_WHEEL_FACTOR
                    } else {
                        1.
                    };
                    let (origin_x, origin_y) = this.map.origin.get();
                    let anchor = (
                        f32::from(event.position.x) - origin_x,
                        f32::from(event.position.y) - origin_y,
                    );
                    this.zoom_map_about(2f32.powf(delta * rate * factor), anchor, cx);
                    cx.stop_propagation();
                }),
            )
            // Browsers report a trackpad pinch as Ctrl with the wheel. GPUI sends its own event,
            // whose delta is the relative change in scale.
            .on_pinch(cx.listener(|this, event: &gpui_kit::PinchEvent, _, cx| {
                let (origin_x, origin_y) = this.map.origin.get();
                let anchor = (
                    f32::from(event.position.x) - origin_x,
                    f32::from(event.position.y) - origin_y,
                );
                // The start and end of a gesture can carry no change.
                if event.delta != 0. {
                    this.zoom_map_about(1. + event.delta, anchor, cx);
                }
                cx.stop_propagation();
            }))
            .into_any_element()
    }

    /// Selects a resource or expands a group. Clicks and Enter or Space on a
    /// focused node share this path, so keyboard and pointer behave the same.
    pub(super) fn activate_map_node(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.map.cache.clone() else {
            return;
        };
        let Some(node) = view.nodes.get(index) else {
            return;
        };
        if let Some(focus) = self.map.node_focus(&node.item) {
            focus.focus(window, cx);
        }
        let super::TopologyLoad::Ready(topology) = &self.map.topology else {
            return;
        };
        match &node.item {
            FlowItem::Resource(index) if topology.nodes[*index].selectable => {
                self.open_resource(topology.nodes[*index].summary.clone(), window, cx);
            }
            FlowItem::Resource(_) => {}
            FlowItem::Group { kind, .. } => {
                if !self.map.expanded.remove(kind) {
                    self.map.expanded.insert(kind.clone());
                }
                self.rebuild_map_at_current_viewport();
                cx.notify();
            }
        }
    }
}

pub(super) fn measure_canvas(
    origin: &std::cell::Cell<(f32, f32)>,
    size: &std::cell::Cell<(f32, f32)>,
    bounds: gpui_kit::Bounds<gpui_kit::Pixels>,
    window: &mut Window,
    entity: gpui_kit::EntityId,
) {
    origin.set((f32::from(bounds.origin.x), f32::from(bounds.origin.y)));
    let measured = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    if size.get() != measured {
        size.set(measured);
        window.on_next_frame(move |_, cx| cx.notify(entity));
    }
}
