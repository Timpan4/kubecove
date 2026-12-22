//! Long row lists inside an ancestor scroller, such as the page or the detail
//! panel body, which `list` cannot own because it needs its own fixed height.
//! A row renders when it intersects the scroller's clip, grown by the log
//! list's overdraw, or when its height is unknown. A known minimum lets us
//! defer measuring rows outside that band and reserve space for them instead.
//! Heights are measured at prepaint and cached by a row
//! id that the caller derives from everything that sets the row's height.

use super::{clipped::Clipped, timeline::RAIL_EXTENSION};
use gpui_kit::{
    AnyElement, App, AvailableSpace, Edges, EntityId, Window, canvas, div, prelude::*, px,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;

/// The overdraw `logs_state.rs` gives the log list.
const OVERDRAW: f32 = 400.;

/// The id of a row whose height follows from `parts`.
pub(super) fn row_id(parts: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    parts.hash(&mut hasher);
    hasher.finish()
}

#[derive(Clone, Default)]
pub(super) struct Windowed {
    slots: Rc<RefCell<Vec<Slot>>>,
    unwrapped: bool,
}

#[derive(Default)]
struct Slot {
    min_height: f32,
    /// The width the heights were measured at.
    width: f32,
    heights: HashMap<u64, f32>,
    /// Window-space list top and clip at the last prepaint.
    band: Option<(f32, f32, f32)>,
    scope: Option<u64>,
    scroll: f32,
}

pub(super) struct ScrollLayout {
    pub scope: u64,
    pub scroll: f32,
    /// Upper bound on the visible bottom relative to this list before scrolling.
    pub initial_end: f32,
    pub min_height: f32,
}

/// Preserve the scroll extent with spacers between rendered rows.
fn row_children(
    tops: &[f32],
    shown: impl Fn(usize) -> bool,
    mut render: impl FnMut(usize) -> AnyElement,
) -> (Vec<Option<usize>>, Vec<AnyElement>) {
    let mut plan: Vec<Option<usize>> = Vec::new();
    let mut children: Vec<AnyElement> = Vec::new();
    let mut skipped: Option<usize> = None;
    for index in 0..tops.len() - 1 {
        if shown(index) {
            if let Some(start) = skipped.take() {
                plan.push(None);
                children.push(
                    div()
                        .flex_none()
                        .h(px(tops[index] - tops[start]))
                        .into_any_element(),
                );
            }
            plan.push(Some(index));
            children.push(render(index));
        } else if skipped.is_none() {
            skipped = Some(index);
        }
    }
    if let Some(start) = skipped {
        plan.push(None);
        children.push(
            div()
                .flex_none()
                .h(px(tops[tops.len() - 1] - tops[start]))
                .into_any_element(),
        );
    }
    (plan, children)
}

/// A block that fills its parent, whose rows `build` chooses at prepaint, from
/// the band of the block the ancestor scroller's clip shows: `(start, end)` from
/// the block's top, or `None` when the clip is empty.
pub(super) fn clipped_canvas(
    build: impl FnOnce(Option<(f32, f32)>, &mut Window, &mut App) -> Vec<AnyElement> + 'static,
) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let clip = window.content_mask().bounds;
            let visible = clip.size.width > px(0.) && clip.size.height > px(0.);
            let band = visible.then(|| {
                (
                    f32::from(clip.top() - bounds.top()),
                    f32::from(clip.bottom() - bounds.top()),
                )
            });
            let mut child = div()
                .flex()
                .flex_col()
                .w_full()
                .children(build(band, window, cx))
                .into_any_element();
            child.layout_as_root(bounds.size.map(AvailableSpace::Definite), window, cx);
            child.prepaint_at(bounds.origin, window, cx);
            child
        },
        |_, mut child, window, cx| child.paint(window, cx),
    )
    .size_full()
}

/// `clipped_canvas` in a block `height` high.
fn clipped_rows(
    height: f32,
    build: impl FnOnce(Option<(f32, f32)>, &mut Window, &mut App) -> Vec<AnyElement> + 'static,
) -> gpui_kit::Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .h(px(height))
        .child(clipped_canvas(build))
}

/// The rows `height` high that `fixed_rows` would show for the band
/// `start..=end`: row `i` shows when `(i + 1) * height >= start` and
/// `i * height <= end`.
fn uniform_range(count: usize, height: f32, start: f32, end: f32) -> Option<Range<usize>> {
    if count == 0 || height <= 0. || end < 0. {
        return None;
    }
    let first = (start / height - 1.).ceil().max(0.);
    let last = (end / height).floor();
    if first > last || first >= count as f32 {
        return None;
    }
    let (first, last) = (first as usize, (last as usize).min(count - 1));
    Some(first..last + 1)
}

fn row_tops(slot: &Slot, ids: &[u64]) -> Vec<f32> {
    let mut tops = Vec::with_capacity(ids.len() + 1);
    let mut top = 0.;
    tops.push(top);
    for id in ids {
        top += slot.heights.get(id).copied().unwrap_or(slot.min_height);
        tops.push(top);
    }
    tops
}

impl Windowed {
    /// Fixed table geometry is independent of width. Use it to lay out the
    /// complete scroll extent before choosing rows from this frame's clip.
    pub(super) fn fixed_tops(&self, slot: usize, ids: &[u64]) -> Option<Vec<f32>> {
        if !self.unwrapped {
            return None;
        }
        let slots = self.slots.borrow();
        let slot = slots.get(slot)?;
        ids.iter()
            .all(|id| slot.heights.contains_key(id))
            .then(|| row_tops(slot, ids))
    }

    pub(super) fn fixed_rows(
        tops: Vec<f32>,
        mut render: impl FnMut(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> gpui_kit::Div {
        let height = *tops.last().expect("row tops include zero");
        clipped_rows(height, move |band, window, cx| {
            row_children(
                &tops,
                |i| band.is_some_and(|(start, end)| tops[i + 1] >= start && tops[i] <= end),
                |i| render(i, window, cx),
            )
            .1
        })
    }

    /// `count` rows each `height` high. The clip alone gives the rows it
    /// shows, so choosing them does no work per row; the rows above and below
    /// collapse into one spacer each.
    pub(super) fn uniform_rows(
        count: usize,
        height: f32,
        mut render: impl FnMut(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> gpui_kit::Div {
        clipped_rows(count as f32 * height, move |band, window, cx| {
            let spacer = |rows: usize| {
                div()
                    .flex_none()
                    .h(px(rows as f32 * height))
                    .into_any_element()
            };
            let Some(shown) =
                band.and_then(|(start, end)| uniform_range(count, height, start, end))
            else {
                return if count == 0 {
                    Vec::new()
                } else {
                    vec![spacer(count)]
                };
            };
            let mut children = Vec::with_capacity(shown.len() + 2);
            if shown.start > 0 {
                children.push(spacer(shown.start));
            }
            for index in shown.start..shown.end {
                children.push(render(index, window, cx));
            }
            if shown.end < count {
                children.push(spacer(count - shown.end));
            }
            children
        })
    }

    /// Reopening the same content can reuse its geometry. Translate its last
    /// window position by the ancestor's scroll change before choosing rows.
    pub(super) fn scrolled_rows(
        &self,
        slot: usize,
        ids: Vec<u64>,
        layout: &ScrollLayout,
        entity: EntityId,
        render: impl FnMut(usize) -> AnyElement,
    ) -> gpui_kit::Div {
        let mut slots = self.slots.borrow_mut();
        if slots.len() <= slot {
            slots.resize_with(slot + 1, Slot::default);
        }
        let state = &mut slots[slot];
        if state.scope != Some(layout.scope) {
            *state = Slot {
                scope: Some(layout.scope),
                min_height: layout.min_height,
                band: Some((0., 0., layout.initial_end)),
                ..Default::default()
            };
        }
        // The immutable scope includes every row and both expansion states.
        // Retain their geometry until the scope or measured width changes.
        if let Some((top, _, _)) = &mut state.band {
            *top += layout.scroll - state.scroll;
        }
        state.scroll = layout.scroll;
        drop(slots);
        self.rows(slot, ids, entity, render)
    }

    /// Table rows never wrap. Their measured heights also hold after a width change.
    pub(super) fn unwrapped() -> Self {
        Self {
            slots: Rc::default(),
            unwrapped: true,
        }
    }

    /// The rows of list `slot` (one per independent list sharing this state),
    /// stacked with no gap. `render(index)` builds row `index`.
    pub(super) fn rows(
        &self,
        slot: usize,
        ids: Vec<u64>,
        entity: EntityId,
        mut render: impl FnMut(usize) -> AnyElement,
    ) -> gpui_kit::Div {
        let mut slots = self.slots.borrow_mut();
        if slots.len() <= slot {
            slots.resize_with(slot + 1, Slot::default);
        }
        let state = &slots[slot];
        let tops = row_tops(state, &ids);
        let band = state.band.map(|(top, clip_top, clip_bottom)| {
            // scrolled_rows already translates the band by this frame's scroll.
            // Keep a row on either side for the timeline rail and rounding.
            let overdraw = if state.min_height > 0. {
                state.min_height + RAIL_EXTENSION
            } else {
                OVERDRAW
            };
            (clip_top - top - overdraw, clip_bottom - top + overdraw)
        });
        let shown = |index: usize| {
            if let Some((start, end)) = band {
                let in_band = tops[index + 1] >= start && tops[index] <= end;
                if state.min_height > 0. {
                    // Keep the unmeasured prefix at its estimated height until
                    // scrolled into view, so it cannot move the destination.
                    return in_band
                        && (tops[index + 1] > start + state.min_height
                            || state.heights.contains_key(&ids[index]));
                }
                if in_band {
                    return true;
                }
            }
            !state.heights.contains_key(&ids[index])
        };
        let (plan, children) = row_children(&tops, shown, |index| {
            Clipped::new(
                render(index),
                Edges {
                    bottom: px(RAIL_EXTENSION),
                    ..Default::default()
                },
            )
            .into_any_element()
        });
        drop(slots);
        let state = self.slots.clone();
        let unwrapped = self.unwrapped;
        div()
            .flex()
            .flex_col()
            .children(children)
            .on_children_prepainted(move |bounds, window: &mut Window, _| {
                let Some(first) = bounds.first() else {
                    return;
                };
                let mut slots = state.borrow_mut();
                let state = &mut slots[slot];
                let width = f32::from(first.size.width);
                let resized = !unwrapped && state.width != width;
                if resized {
                    state.width = width;
                    state.heights.clear();
                }
                let heights = &mut state.heights;
                for (child, bounds) in plan.iter().zip(&bounds) {
                    if let Some(index) = child {
                        heights.insert(ids[*index], f32::from(bounds.size.height));
                    }
                }
                let top = f32::from(first.origin.y);
                let clip = window.content_mask().bounds;
                let (clip_top, clip_bottom) = (f32::from(clip.top()), f32::from(clip.bottom()));
                state.band = Some((top, clip_top, clip_bottom));
                // A spacer in the actual clip means the predicted band missed a row.
                let missing = resized
                    || plan.iter().zip(&bounds).any(|(index, bounds)| {
                        index.is_none()
                            && bounds.bottom() >= clip.top()
                            && bounds.top() <= clip.bottom()
                    });
                if missing {
                    window.on_next_frame(move |_, cx| cx.notify(entity));
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A cold jump must neither build the unmeasured prefix nor leave the
    // destination blank. Clipping alone hides both failures from a screenshot.
    #[test]
    fn timeline_jump_only_builds_the_destination_band() {
        let rows = Windowed::default();
        let mut built = Vec::new();
        let layout = ScrollLayout {
            scope: 1,
            scroll: -44_000.,
            initial_end: 440.,
            min_height: 44.,
        };
        let _list = rows.scrolled_rows(0, (0..2000).collect(), &layout, 1_u64.into(), |index| {
            built.push(index);
            div().into_any_element()
        });
        assert!(built.contains(&1000) && built.contains(&1009));
        assert!(
            built.len() <= 16,
            "built {} rows for a ten-row clip",
            built.len()
        );
    }
}
