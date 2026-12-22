//! Resolve sticky rows from the same measured offsets and scroll clip as
//! virtualization. Each control is mounted once, including its focus handle.
use super::super::windowed::clipped_canvas;
use super::rows_view::Prepared;
use crate::model::Entry;
use crate::targets::TestSupportExt;
use gpui_kit::{AnyElement, App, Div, div, prelude::*, px};
use std::rc::Rc;

pub(super) const HEADER: f32 = 40.;

fn groups(entries: &[Entry], tops: &[f32], start: f32) -> [Option<usize>; 2] {
    let mut owner = None;
    let mut kind = None;
    let mut kind_start = start;
    for (i, entry) in entries.iter().enumerate() {
        if tops[i] > kind_start {
            break;
        }
        match entry {
            Entry::Group { .. } if tops[i] <= start => {
                owner = Some(i);
                kind = None;
                kind_start = start + tops[i + 1] - tops[i];
            }
            Entry::Group { .. } => break,
            Entry::Type { .. } => kind = Some(i),
            Entry::Row(_) => {}
        }
    }
    [owner, kind]
}

pub(super) fn inset(entries: &[Entry], tops: &[f32], index: usize) -> f32 {
    HEADER
        + groups(&entries[..index], tops, tops[index])
            .into_iter()
            .flatten()
            .map(|i| tops[i + 1] - tops[i])
            .sum::<f32>()
}

/// The height of the header and every entry.
pub(super) fn height(tops: &[f32]) -> f32 {
    tops.last()
        .map_or(HEADER, |entries_height| HEADER + entries_height)
}

/// The header and the entries the clip shows, in a block `height` high.
pub(super) fn rows(
    tops: Rc<[f32]>,
    header: Div,
    prepared: Rc<Prepared>,
    render: impl Fn(&Prepared, usize, &mut App) -> AnyElement + 'static,
) -> impl IntoElement {
    clipped_canvas(move |band, _, cx| {
        let entries = &prepared.page.entries;
        let (clip_top, clip_bottom) = band.unwrap_or_default();
        let clip_top = clip_top.max(0.);
        let block_at = |y: f32| div().absolute().top(px(y)).left_0().right_0();

        let mut pinned = block_at(clip_top)
            .id("table-headers")
            .test_support()
            .flex()
            .flex_col()
            .child(header);
        let mut pinned_height = HEADER;
        for index in groups(entries, &tops, clip_top).into_iter().flatten() {
            pinned = pinned.child(render(&prepared, index, cx));
            pinned_height += tops[index + 1] - tops[index];
        }
        let mut children = vec![pinned.into_any_element()];

        // Clip the first partial row below the pinned stack. Preserve the row
        // order for Tab navigation and the full horizontal scroll range.
        let pinned_bottom = clip_top + pinned_height;
        for index in 0..entries.len() {
            let top = HEADER + tops[index];
            let bottom = HEADER + tops[index + 1];
            if top >= clip_bottom {
                break;
            }
            if bottom <= pinned_bottom {
                continue;
            }

            let hidden = (pinned_bottom - top).max(0.);
            let row = render(&prepared, index, cx);
            children.push(
                block_at(top + hidden)
                    .overflow_hidden()
                    .h(px(bottom - top - hidden))
                    .child(div().mt(px(-hidden)).child(row))
                    .into_any_element(),
            );
        }

        children
    })
}
