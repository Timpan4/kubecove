//! Smooth-step edges and closed arrows from `topology-implementation.ts`.
//!
//! Edges are painted, not elements. Each run of consecutive edges in one state
//! is built into one stroke path and one arrow fill path at the current canvas
//! origin and viewport transform, and cached while those inputs stay fixed.
//!
//! While edges move (`flow.rs`), the dashes of an active run are built again
//! each frame at their phase, and its arrows come from the cached path.
use super::HANDLE_HALF;
use super::flow::{self, EdgeMotion, Track};
use crate::{
    theme::{Palette, Tokens},
    topology::{self, EdgeState, FlowNode, Segment, Viewport},
};
use gpui_kit::{Bounds, Hsla, Path, PathBuilder, Pixels, Point, Window, fill, point, px, size};
use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

/// The pulse's dot and its halo in flow units, from `.ownership-map-pulse` and
/// `.ownership-map-pulse-halo` in `App.css`, and the halo's opacity.
const PULSE_DOT: f32 = 6.;
const PULSE_HALO: f32 = 12.;
const PULSE_HALO_OPACITY: f32 = 0.25;

struct EdgePaint {
    segments: Vec<Segment>,
    end: (f32, f32),
    state: EdgeState,
    /// A pulse travels along the edge while live updates are current.
    pulses: bool,
    bounds: (f32, f32, f32, f32),
    /// The path as a polyline, built the first time the edge moves.
    track: OnceCell<Track>,
}

impl EdgePaint {
    fn track(&self) -> &Track {
        self.track.get_or_init(|| Track::new(&self.segments))
    }
}

pub(super) struct PreparedEdges {
    source: Vec<EdgePaint>,
    cached: RefCell<Option<CachedPaths>>,
    visible: RefCell<Option<VisibleViewport>>,
}

struct VisibleViewport {
    viewport: Option<Viewport>,
    canvas: (f32, f32),
    items: Rc<VisibleItems>,
}

pub(super) struct VisibleItems {
    pub nodes: Vec<usize>,
    pub edges: Vec<usize>,
}

/// Cached batched paths for one canvas origin, viewport, and visible edge list.
struct CachedPaths {
    origin: Point<Pixels>,
    viewport: Viewport,
    indices: Vec<usize>,
    runs: Vec<PaintedRun>,
}

struct PaintedRun {
    start: usize,
    end: usize,
    state: EdgeState,
    stroke: Option<Path>,
    arrows: Option<Path>,
}

/// The flow-space box an edge stays inside: both node cards, which
/// viewport culling tests against the visible area.
pub(super) fn edge_bounds(source: &FlowNode, target: &FlowNode) -> (f32, f32, f32, f32) {
    (
        source.x.min(target.x),
        source.y.min(target.y),
        (source.x + source.width).max(target.x + target.width),
        (source.y + source.height).max(target.y + target.height),
    )
}

impl PreparedEdges {
    pub fn new(view: &topology::View) -> Self {
        let source = view
            .edges
            .iter()
            .map(|edge| {
                let source = &view.nodes[edge.source];
                let target = &view.nodes[edge.target];
                let end = (target.x - HANDLE_HALF, target.y + target.height / 2.);
                EdgePaint {
                    segments: topology::edge_path(
                        (
                            source.x + source.width + HANDLE_HALF,
                            source.y + source.height / 2.,
                        ),
                        end,
                    ),
                    end,
                    state: edge.state,
                    pulses: flow::pulses(edge),
                    bounds: edge_bounds(source, target),
                    track: OnceCell::new(),
                }
            })
            .collect();
        Self {
            source,
            cached: RefCell::default(),
            visible: RefCell::default(),
        }
    }

    /// The owning graph has its own cache. Edge animation reuses its viewport
    /// membership while the canvas and transform stay fixed.
    pub fn visible(
        &self,
        view: &topology::View,
        viewport: Option<Viewport>,
        canvas: (f32, f32),
        shown: impl Fn((f32, f32, f32, f32)) -> bool,
    ) -> Rc<VisibleItems> {
        if let Some(cached) = self.visible.borrow().as_ref()
            && cached.viewport == viewport
            && cached.canvas == canvas
        {
            return cached.items.clone();
        }
        let items = Rc::new(VisibleItems {
            nodes: view
                .nodes
                .iter()
                .enumerate()
                .filter_map(|(index, node)| {
                    shown((node.x, node.y, node.x + node.width, node.y + node.height))
                        .then_some(index)
                })
                .collect(),
            edges: self
                .source
                .iter()
                .enumerate()
                .filter_map(|(index, edge)| shown(edge.bounds).then_some(index))
                .collect(),
        });
        *self.visible.borrow_mut() = Some(VisibleViewport {
            viewport,
            canvas,
            items: items.clone(),
        });
        items
    }

    pub fn paint(
        &self,
        origin: Point<Pixels>,
        indices: &[usize],
        viewport: Viewport,
        motion: Option<EdgeMotion>,
        window: &mut Window,
    ) {
        let _span = crate::frame_profile::scope("map", "paint_edges");
        let offset = point(origin.x + px(viewport.x), origin.y + px(viewport.y));
        let mut cached = self.cached.borrow_mut();
        let cached = match &mut *cached {
            Some(cached)
                if cached.origin == origin
                    && cached.viewport == viewport
                    && cached.indices == indices =>
            {
                cached
            }
            stale => {
                let _span = crate::frame_profile::scope("map", "prepare_edges");
                let mut runs = Vec::new();
                let mut start = 0;
                while start < indices.len() {
                    let state = self.source[indices[start]].state;
                    let len = indices[start..]
                        .iter()
                        .position(|&index| self.source[index].state != state)
                        .unwrap_or(indices.len() - start);
                    let end = start + len;
                    let (_, width, marker) = style(&state);
                    let flowing = motion.filter(|_| state == EdgeState::Active);
                    let stroke = if flowing.is_none() {
                        self.build_stroke(&indices[start..end], offset, viewport.zoom, state, width)
                    } else {
                        None
                    };
                    let arrows = self.build_arrows(
                        &indices[start..end],
                        offset,
                        viewport.zoom,
                        width,
                        marker,
                    );
                    runs.push(PaintedRun {
                        start,
                        end,
                        state,
                        stroke,
                        arrows,
                    });
                    start = end;
                }
                stale.insert(CachedPaths {
                    origin,
                    viewport,
                    indices: indices.to_vec(),
                    runs,
                })
            }
        };
        for run in &mut cached.runs {
            let (color, width, _) = style(&run.state);
            let flowing = motion.filter(|_| run.state == EdgeState::Active);
            if flowing.is_none() {
                if run.stroke.is_none() {
                    run.stroke = self.build_stroke(
                        &indices[run.start..run.end],
                        offset,
                        viewport.zoom,
                        run.state,
                        width,
                    );
                }
                if let Some(path) = &run.stroke {
                    window.paint_path(path.clone(), color);
                }
            }
            if let Some(path) = &run.arrows {
                window.paint_path(path.clone(), color);
            }
            if let Some(motion) = flowing
                && let Some(path) = self.flowing_dashes(
                    &indices[run.start..run.end],
                    offset,
                    viewport.zoom,
                    width,
                    motion.flow,
                )
            {
                window.paint_path(path, color);
            }
        }
        if let Some(turn) = motion.and_then(|motion| motion.pulse) {
            self.paint_pulses(indices, offset, viewport.zoom, turn, window);
        }
    }

    fn build_stroke(
        &self,
        indices: &[usize],
        offset: Point<Pixels>,
        zoom: f32,
        state: EdgeState,
        width: f32,
    ) -> Option<Path> {
        let at = |(x, y): (f32, f32)| point(offset.x + px(x * zoom), offset.y + px(y * zoom));
        let mut stroke = PathBuilder::stroke(px(width * zoom));
        if state == EdgeState::Active {
            let dash = px(flow::DASH * zoom);
            stroke = stroke.dash_array(&[dash, dash]);
        }
        for &index in indices {
            for segment in &self.source[index].segments {
                match *segment {
                    Segment::Move(x, y) => stroke.move_to(at((x, y))),
                    Segment::Line(x, y) => stroke.line_to(at((x, y))),
                    Segment::Quad { control, to } => stroke.curve_to(at(to), at(control)),
                }
            }
        }
        stroke.build().ok()
    }

    fn build_arrows(
        &self,
        indices: &[usize],
        offset: Point<Pixels>,
        zoom: f32,
        width: f32,
        marker: f32,
    ) -> Option<Path> {
        let at = |(x, y): (f32, f32)| point(offset.x + px(x * zoom), offset.y + px(y * zoom));
        // xyflow's `ArrowClosed` marker: a 20-unit viewBox scaled by the
        // marker size in stroke widths, tip on the target handle.
        let scale = marker * width / 20.;
        let mut arrow = PathBuilder::fill();
        for &index in indices {
            let (x, y) = self.source[index].end;
            arrow.add_polygon(
                &[
                    at((x - 5. * scale, y - 4. * scale)),
                    at((x, y)),
                    at((x - 5. * scale, y + 4. * scale)),
                ],
                true,
            );
        }
        arrow.build().ok()
    }

    /// One stroke holding the dashes of the active edges of `indices` at `phase`
    /// of a dash period, in window coordinates.
    fn flowing_dashes(
        &self,
        indices: &[usize],
        offset: Point<Pixels>,
        zoom: f32,
        width: f32,
        phase: f32,
    ) -> Option<Path> {
        let at = |(x, y): (f32, f32)| point(offset.x + px(x * zoom), offset.y + px(y * zoom));
        let mut stroke = PathBuilder::stroke(px(width * zoom));
        let mut dash = Vec::new();
        let mut drawn = false;
        for &index in indices {
            let track = self.source[index].track();
            for (start, end) in flow::dashes(track.length(), phase) {
                track.slice(start, end, &mut dash);
                let Some((&first, rest)) = dash.split_first() else {
                    continue;
                };
                stroke.move_to(at(first));
                for &to in rest {
                    stroke.line_to(at(to));
                }
                drawn = true;
            }
        }
        drawn.then(|| stroke.build().ok()).flatten()
    }

    /// A dot and its halo on each pulsing edge of `indices`, `turn` of the way along it.
    fn paint_pulses(
        &self,
        indices: &[usize],
        offset: Point<Pixels>,
        zoom: f32,
        turn: f32,
        window: &mut Window,
    ) {
        let color = Palette::sky300();
        let opacity = flow::pulse_opacity(turn);
        for &index in indices {
            let edge = &self.source[index];
            if !edge.pulses {
                continue;
            }
            let track = edge.track();
            let Some((x, y)) = track.at(track.length() * turn) else {
                continue;
            };
            let center = point(offset.x + px(x * zoom), offset.y + px(y * zoom));
            for (diameter, alpha) in [(PULSE_HALO, PULSE_HALO_OPACITY), (PULSE_DOT, 1.)] {
                let diameter = px(diameter * zoom);
                window.paint_quad(
                    fill(
                        Bounds::centered_at(center, size(diameter, diameter)),
                        color.opacity(alpha * opacity),
                    )
                    .corner_radii(diameter / 2.),
                );
            }
        }
    }
}

fn style(state: &EdgeState) -> (Hsla, f32, f32) {
    let (color, width, opacity, marker) = match state {
        EdgeState::Idle => (Tokens::muted_foreground(), 1.6, 0.62, 14.),
        EdgeState::Active => (Tokens::primary(), 2.6, 1., 18.),
        EdgeState::Inactive => (Tokens::muted_foreground(), 1.6, 0.2, 14.),
    };
    (color.opacity(opacity), width, marker)
}
