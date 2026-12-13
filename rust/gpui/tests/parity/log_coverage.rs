use super::*;
use gpui_kit::test::TestEventExt;
use gpui_kit::{InputEvent, ScrollDelta, ScrollEvent, point, px};

pub(super) fn check(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App, check: &str) {
    match check {
        "emit-log" => {}
        "log-wrap" => {
            let before = window.find(("log-row", 0usize)).bounds().size.height;
            window.click("log-wrap", cx);
            window.render_frame(cx);
            assert!(window.find(("log-row", 0usize)).bounds().size.height < before);
            window.click("log-wrap", cx);
            window.render_frame(cx);
            assert_eq!(
                window.find(("log-row", 0usize)).bounds().size.height,
                before
            );
        }
        "log-compact-wrap" => {
            let row = ("log-row", 0usize);
            let summary = ("log-summary", 0usize);
            let bounds = window.find(row).bounds();
            assert!(
                bounds.right() <= window.find("log-viewport").bounds().right(),
                "{bounds:?}"
            );
            let summary_bounds = window.find(summary).bounds();
            assert!(summary_bounds.right() <= bounds.right());
            let collapsed = summary_bounds.size.height;
            let short = window.find(("log-summary", 1usize)).bounds().size.height;
            assert_eq!(collapsed, short);
            let structured = window.find(("log-summary", 2usize)).bounds().size.height;
            assert_eq!(
                structured, short,
                "a decoded line break must leave the row compact"
            );
            window.click(summary, cx);
            window.render_frame(cx);
            window.find(("log-copy", 0usize));
            assert!(window.find(summary).bounds().size.height > collapsed);
        }
        "log-compact-source" => {
            assert_eq!(
                window.find(("log-row", 0usize)).label(),
                Some("boot payments-api")
            );
            let source = window.find(("log-source", 0usize)).bounds();
            let headline = window.find(("log-summary", 0usize)).bounds();
            let viewport = window.find("log-viewport").bounds();
            assert!(source.right() <= headline.left());
            assert!(source.top() < headline.bottom() && headline.top() < source.bottom());
            assert!(source.size.width < headline.size.width);
            assert!(headline.right() <= viewport.right());
            window.click(("log-summary", 0usize), cx);
            window.render_frame(cx);
            let expanded_source = window.find(("log-source", 0usize)).bounds();
            let expanded = window.find(("log-summary", 0usize)).bounds();
            assert!(expanded_source.bottom() <= expanded.top());
            assert_eq!(expanded.left(), source.left());
            assert_eq!(expanded.right(), headline.right());
        }
        "log-expanded-field" => {
            let row = ("log-row", 0usize);
            assert_eq!(window.find(row).label(), Some("JSON row"));
            window.click(row, cx);
            window.render_frame(cx);
            assert!(window.find(("log-details", 0usize)).visible());
            assert!(window.find(("log-copy", 0usize)).visible());
            let details = window.within(("log-details", 0usize));
            let short = details.find(("log-field", 0usize)).bounds();
            let long = details.find(("log-field", 1usize)).bounds();
            assert!(long.right() <= window.find("log-viewport").bounds().right());
            assert!(long.size.height > short.size.height);
        }
        "log-scroll-back" => {
            // Scroll the outer pane at its left padding, outside the nested log list.
            let panel = window.find("detail-body").bounds();
            let bottom = window.find("log-viewport").bounds().bottom();
            if bottom > panel.bottom() {
                let position = panel.origin + point(px(4.), px(4.));
                window.pointer_move(position, None, cx);
                window.dispatch_event(
                    ScrollEvent {
                        position,
                        delta: ScrollDelta::Pixels(point(px(0.), panel.bottom() - bottom)),
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
                window.render_frame(cx);
            }
            let bounds = window.find("log-viewport").bounds();
            assert!(bounds.size.height >= px(96.));
            let check_edge = |window: &gpui_kit::Window, position: usize| {
                let row = window.find(("log-row", position));
                let viewport = window.find("log-viewport").bounds();
                let clip = viewport.intersect(&window.find("detail-body").bounds());
                // A wrapped line can be taller than the viewport. Its leading
                // or trailing edge must be reachable, with no wasted space.
                let visible = row.bounds().intersect(&clip);
                let edge_in_view = if position == 0 {
                    row.bounds().top() >= clip.top()
                } else {
                    row.bounds().bottom() <= clip.bottom()
                };
                assert!(
                    row.visible()
                        && edge_in_view
                        && clip.bottom() <= window.viewport_size().height
                        && clip.size.height >= px(96.)
                        && visible.size.height + px(1.)
                            >= row.bounds().size.height.min(clip.size.height - px(2.)),
                    "row {position} {:?} outside {clip:?}",
                    row.bounds()
                );
            };
            check_edge(window, 199);
            // GPUI only knows the heights of measured rows. Scroll through
            // successive batches and require progress on every wheel event.
            window.pointer_move(bounds.center(), None, cx);
            // Exercise both directions, then leave the reader scrolled back.
            // The next arrival must offer Jump instead of following the tail.
            for (target, direction) in [(0usize, 1.), (199, -1.), (0, 1.)] {
                let mut previous = None;
                for _ in 0..=200 {
                    let viewport = window.find("log-viewport").bounds();
                    let clip = viewport.intersect(&window.find("detail-body").bounds());
                    let rows = window.elements();
                    let visible = rows.iter().filter_map(|row| {
                        let gpui_kit::ElementId::NamedInteger(name, index) = row.path().last()?
                        else {
                            return None;
                        };
                        let rect = row.bounds();
                        (name.as_ref() == "log-row"
                            && row.visible()
                            && rect.intersect(&clip).size.height > px(0.))
                        .then_some((usize::try_from(*index).unwrap(), rect))
                    });
                    // A long wrapped row may consume several wheels without
                    // changing its index. Measure its edge relative to the pane.
                    let (index, rect) = if target == 0 {
                        visible.min_by_key(|row| row.0)
                    } else {
                        visible.max_by_key(|row| row.0)
                    }
                    .expect("visible log rows");
                    let gap = if target == 0 {
                        clip.top() - rect.top()
                    } else {
                        rect.bottom() - clip.bottom()
                    };
                    let remaining = (index.abs_diff(target), gap);
                    if let Some(last) = previous {
                        assert!(
                            remaining < last,
                            "scroll stalled toward {target} at row {index}, gap {gap:?}"
                        );
                    }
                    if index == target && gap <= px(0.) {
                        break;
                    }
                    previous = Some(remaining);
                    window.dispatch_event(
                        ScrollEvent {
                            position: clip.center(),
                            delta: ScrollDelta::Pixels(point(
                                px(0.),
                                clip.size.height * (10. * direction),
                            )),
                            ..Default::default()
                        }
                        .to_platform_input(),
                        cx,
                    );
                    window.render_frame(cx);
                }
                check_edge(window, target);
            }
        }
        "log-jump" => {
            assert_eq!(window.find("log-jump").label(), Some("1 new line"));
            window.click("log-jump", cx);
            window.render_frame(cx);
            assert!(window.elements().iter().any(|element| {
                element.visible()
                    && element
                        .label()
                        .is_some_and(|label| label.contains("Newest controlled line"))
            }));
            assert!(window.try_find("log-jump").is_none());
        }
        _ => panic!("unknown log check {check}"),
    }
}
