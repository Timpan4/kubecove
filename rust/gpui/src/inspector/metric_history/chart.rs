//! One chart, painted as GPUI paths like the map's edges. The paths are built once for each place
//! and size, and again when a read brings other samples.

use super::model::Plot;
use crate::theme::Tokens;
use gpui_kit::{
    Bounds, Hsla, IntoElement, Path, PathBuilder, Pixels, Styled, canvas, fill, point, px, size,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const HEIGHT: f32 = 72.;
/// Keeps a line at the top or bottom of the scale whole.
const INSET: f32 = 3.;
const LINE: f32 = 1.5;
const DOT: f32 = 3.;

/// The hues of `history.ts`, then neutral. A repeated hue would name two containers the same.
pub(super) fn color(slot: usize) -> Hsla {
    const HUES: [u32; 5] = [0x338ced, 0xe76624, 0x00a888, 0xd28e05, 0xe24d8b];
    HUES.get(slot)
        .map_or_else(Tokens::muted_foreground, |hue| gpui_kit::rgb(*hue).into())
}

struct Painted {
    bounds: Bounds<Pixels>,
    dashes: Option<Path>,
    lines: Vec<(Path, Hsla)>,
    /// Samples between two gaps, which have no line.
    dots: Vec<(Bounds<Pixels>, Hsla)>,
}

pub(super) struct Chart {
    pub(super) plot: Plot,
    painted: RefCell<Option<Painted>>,
    /// Where it was painted last, for the pointer.
    area: Cell<Bounds<Pixels>>,
}

impl Chart {
    pub(super) fn new(plot: Plot) -> Rc<Self> {
        Rc::new(Self {
            plot,
            painted: RefCell::default(),
            area: Cell::default(),
        })
    }

    /// The step nearest to the pointer.
    pub(super) fn step_at(&self, x: Pixels) -> Option<usize> {
        let area = self.area.get();
        let width = f32::from(area.size.width);
        if width <= 0. {
            return None;
        }
        let part = (f32::from(x - area.origin.x) / width).clamp(0., 1.);
        Some((part * self.plot.last as f32).round() as usize)
    }

    fn x(&self, step: usize, area: Bounds<Pixels>) -> Pixels {
        area.origin.x + area.size.width * (step as f32 / self.plot.last.max(1) as f32)
    }

    fn y(&self, value: f64, area: Bounds<Pixels>) -> Pixels {
        let height = f32::from(area.size.height) - 2. * INSET;
        area.origin.y + px(INSET + height * (1. - (value / self.plot.max) as f32))
    }

    fn build(&self, area: Bounds<Pixels>) -> Painted {
        let mut dashes = PathBuilder::stroke(px(1.)).dash_array(&[px(4.), px(4.)]);
        for value in &self.plot.references {
            let y = self.y(*value, area);
            dashes.move_to(point(area.left(), y));
            dashes.line_to(point(area.right(), y));
        }
        let mut lines = Vec::new();
        let mut dots = Vec::new();
        for line in &self.plot.lines {
            let color = color(line.color);
            let mut stroke = PathBuilder::stroke(px(LINE));
            let mut drawn = false;
            for run in &line.runs {
                let at =
                    |(step, value): (usize, f64)| point(self.x(step, area), self.y(value, area));
                if let [sample] = run.as_slice() {
                    let corner = at(*sample) - point(px(DOT / 2.), px(DOT / 2.));
                    dots.push((Bounds::new(corner, size(px(DOT), px(DOT))), color));
                    continue;
                }
                for (index, sample) in run.iter().enumerate() {
                    if index == 0 {
                        stroke.move_to(at(*sample));
                    } else {
                        stroke.line_to(at(*sample));
                    }
                }
                drawn = true;
            }
            if drawn && let Ok(path) = stroke.build() {
                lines.push((path, color));
            }
        }
        Painted {
            bounds: area,
            dashes: (!self.plot.references.is_empty())
                .then(|| dashes.build().ok())
                .flatten(),
            lines,
            dots,
        }
    }

    /// `read` marks the step whose values show.
    pub(super) fn element(self: &Rc<Self>, read: Option<usize>) -> impl IntoElement + use<> {
        let chart = self.clone();
        canvas(
            |_, _, _| (),
            move |area, (), window, _| {
                chart.area.set(area);
                if !window.content_mask().bounds.intersects(&area) {
                    return;
                }
                let mut painted = chart.painted.borrow_mut();
                if painted.as_ref().is_none_or(|last| last.bounds != area) {
                    *painted = Some(chart.build(area));
                }
                let Some(painted) = painted.as_ref() else {
                    return;
                };
                if let Some(dashes) = &painted.dashes {
                    window.paint_path(dashes.clone(), Tokens::muted_foreground());
                }
                for (path, color) in &painted.lines {
                    window.paint_path(path.clone(), *color);
                }
                for (dot, color) in &painted.dots {
                    window.paint_quad(fill(*dot, *color).corner_radii(px(DOT / 2.)));
                }
                if let Some(step) = read {
                    let x = chart.x(step.min(chart.plot.last), area);
                    let mark = Bounds::new(
                        point(x - px(0.5), area.origin.y),
                        size(px(1.), area.size.height),
                    );
                    window.paint_quad(fill(mark, Tokens::foreground().opacity(0.6)));
                }
            },
        )
        .w_full()
        .h(px(HEIGHT))
    }
}
