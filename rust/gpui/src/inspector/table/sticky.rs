//! Resolve sticky rows from the same measured offsets and scroll clip as
//! virtualization. Each control is mounted once, including its focus handle.
use crate::model::Entry;
use crate::targets::TestSupportExt;
use gpui_kit::{AnyElement, App, Div, div, prelude::*, px};
use std::rc::Rc;

use super::rows_view::Prepared;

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
    HEADER + tops.last().expect("entry tops include zero")
}

/// The header and the entries the clip shows, in a block `height` high.
pub(super) fn rows(
    tops: Rc<[f32]>,
    header: Div,
    prepared: Rc<Prepared>,
    render: impl Fn(&Prepared, usize, &mut App) -> AnyElement + 'static,
) -> impl IntoElement {
    super::super::windowed::clipped_canvas(move |band, _, cx| {
        let entries = &prepared.page.entries;
        let (start, end) = band.unwrap_or_default();
        let start = start.max(0.);
        let at = |y: f32| div().absolute().top(px(y)).left_0().right_0();
        let mut pinned = at(start)
            .id("table-headers")
            .test_support()
            .flex()
            .flex_col()
            .child(header);
        let mut inset = HEADER;
        for i in groups(entries, &tops, start).into_iter().flatten() {
            pinned = pinned.child(render(&prepared, i, cx));
            inset += tops[i + 1] - tops[i];
        }
        let mut children = vec![pinned.into_any_element()];
        // Clip the first partial row below the pinned stack. Preserve the row
        // order for Tab navigation and the full horizontal scroll range.
        let first = start + inset;
        for i in 0..entries.len() {
            let y = HEADER + tops[i];
            let bottom = HEADER + tops[i + 1];
            if y >= end {
                break;
            }
            if bottom <= first {
                continue;
            }
            let hidden = (first - y).max(0.);
            let row = render(&prepared, i, cx);
            children.push(
                at(y + hidden)
                    .overflow_hidden()
                    .h(px(bottom - y - hidden))
                    .child(div().mt(px(-hidden)).child(row))
                    .into_any_element(),
            );
        }
        children
    })
}
