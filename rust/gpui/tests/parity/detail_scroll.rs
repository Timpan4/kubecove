//! A wheel input must move detail content, rather than only draw the same scene.
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{App, InputEvent, ScrollDelta, ScrollEvent, Window, point, px};
use serde_json::Value;

pub(super) fn event_offset(window: &Window) -> gpui_kit::Pixels {
    window.find("detail-body").bounds().top() - window.find("events-search").bounds().top()
}

pub(super) fn verify(window: &mut Window, cx: &mut App, step: &Value) {
    let timeline = super::string(step, "view") == "timeline";
    let anchor = if timeline {
        "incident-timeline"
    } else {
        "events-search"
    };
    let tab = if timeline {
        "show-details"
    } else {
        "show-events"
    };
    let tab_top = window.find(tab).bounds().top();
    let before = window.find(anchor).bounds().top();
    let bounds = window.find("detail-body").bounds();
    assert!(
        window.find("detail-identity").bounds().top() >= bounds.top(),
        "tab inherited another panel's scroll offset"
    );
    let position = point(
        bounds.left() + px(4.),
        bounds.top() + bounds.size.height / 2.,
    );
    window.pointer_move(position, None, cx);
    let scroll = |window: &mut Window, cx: &mut App, pages: f32| {
        window.dispatch_event(
            ScrollEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(0.), -bounds.size.height * pages)),
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
    };
    scroll(window, cx, if timeline { 3. } else { 1. });
    assert!(
        window.find(anchor).bounds().top() < before,
        "detail content did not move after wheel input"
    );
    assert_eq!(window.find(tab).bounds().top(), tab_top);
    assert!(window.find(tab).bounds().bottom() <= bounds.top());
    if timeline {
        assert!(window.find(anchor).bounds().top() < before - bounds.size.height * 2.);
        let warning_visible = |window: &Window| {
            window.elements().iter().any(|entry| {
                entry
                    .label()
                    .is_some_and(|s| s.starts_with("Overflow event "))
                    && bounds.contains(&entry.bounds().center())
            })
        };
        for _ in 0..2 {
            if warning_visible(window) {
                break;
            }
            window.render_frame(cx);
        }
        assert!(
            warning_visible(window),
            "scrolling past the initial timeline rows must reveal a warning"
        );
        // The metadata can mount before it is visible. Keep scrolling through
        // measured rows instead of jumping to an estimated position.
        while !window
            .try_find("metadata-card:Identity")
            .is_some_and(|entry| bounds.contains(&entry.bounds().center()))
        {
            let top = window.find(anchor).bounds().top();
            scroll(window, cx, 0.75);
            assert!(
                window.find(anchor).bounds().top() < top,
                "reached the bottom of Details without seeing the Identity card"
            );
        }
        assert_eq!(window.find(tab).bounds().top(), tab_top);
        assert!(window.find(tab).visible());
    }
}
