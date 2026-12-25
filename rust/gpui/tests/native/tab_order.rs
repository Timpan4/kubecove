//! Failure modes of keyboard use that the web's native buttons, Bits UI and
//! the browser rule out:
//! - Tab passes over a control, reaches a disabled one, stops twice for one
//!   action, or walks another way back than it came;
//! - Tab leaves an open popover or the launcher for the page behind it;
//! - focus is lost with the popover or button that held it, so the next key
//!   press reaches nothing;
//! - Tab lands on a control that is scrolled out of view;
//! - the YAML editor, where Tab indents, holds the keyboard;
//! - a surface that opens by itself takes the next key press;
//! - one press of Enter acts twice.
use super::{Controlled, open};
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{AnyWindowHandle, App, AppContext, TestAppContext, Window, px, size};
use std::sync::{Arc, atomic::Ordering};

const DEPLOYMENT: &str = "resource:Deployment:payments:payments-api:mock-dev";
/// More presses than any view here has stops.
const PASSES: usize = 250;

fn step<R>(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    act: impl FnOnce(&mut Window, &mut App) -> R,
) -> R {
    let result = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let result = act(window, cx);
            window.render_frame(cx);
            result
        })
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
    result
}

/// The focused control. An input, which has no name here, is "input".
fn focused(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Option<String> {
    step(cx, handle, |window, cx| {
        window.focused(cx).map(|_| {
            kubecove_gpui::focused_control(window, cx)
                .map_or_else(|| "input".to_owned(), |id| id.to_string())
        })
    })
}

fn press(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) -> String {
    step(cx, handle, |window, cx| window.press(key, cx));
    focused(cx, handle).unwrap_or_else(|| panic!("no focus after {key}"))
}

fn tab_to(cx: &mut TestAppContext, handle: AnyWindowHandle, target: &str) {
    let mut passed = Vec::new();
    while focused(cx, handle).as_deref() != Some(target) {
        assert!(
            passed.len() < PASSES,
            "Tab never reached {target}: {passed:?}"
        );
        passed.push(press(cx, handle, "tab"));
    }
}

/// Every stop from the first one after `from` until Tab reaches `from` again.
fn walk(cx: &mut TestAppContext, handle: AnyWindowHandle, from: &str, key: &str) -> Vec<String> {
    let mut stops = Vec::new();
    loop {
        let stop = press(cx, handle, key);
        if stop == from {
            return stops;
        }
        stops.push(stop);
        assert!(stops.len() < PASSES, "{key} never came back: {stops:?}");
    }
}

fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) {
    step(cx, handle, |window, cx| window.click(id, cx));
}

fn drawn(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) -> bool {
    step(cx, handle, |window, _| window.try_find(id).is_some())
}

/// The ids of `stops` among `expected`, in walking order.
fn among<'a>(stops: &'a [String], expected: &[&str]) -> Vec<&'a str> {
    stops
        .iter()
        .map(String::as_str)
        .filter(|stop| expected.contains(stop))
        .collect()
}

#[gpui_kit::test]
fn tab_visits_each_control_once_in_visual_order(cx: &mut TestAppContext) {
    let handle = open(cx, Arc::new(Controlled::default()));
    tab_to(cx, handle, "collapse-sidebar");
    let stops = walk(cx, handle, "collapse-sidebar", "tab");
    let expected = [
        "view-all-namespaces",
        "header-workspaces",
        "open-settings",
        "open-palette",
        "namespace-picker",
        "kinds-picker",
        "live-status",
        "health:Total",
        "map-fit",
        "grouping:Flat",
        "sort:Name",
        DEPLOYMENT,
    ];
    assert_eq!(among(&stops, &expected), expected, "{stops:?}");
    // The row and the chevrons repeat what the name and the tree row do.
    for repeated in ["row:", "tree-toggle:", "nav-toggle:"] {
        assert!(
            !stops.iter().any(|stop| stop.starts_with(repeated)),
            "{repeated}: {stops:?}"
        );
    }
    let mut back = walk(cx, handle, "collapse-sidebar", "shift-tab");
    back.reverse();
    assert_eq!(back, stops);
}

#[gpui_kit::test]
fn tab_reaches_the_controls_of_each_page(cx: &mut TestAppContext) {
    let handle = open(cx, Arc::new(Controlled::default()));
    for (page, controls) in [
        (
            "nav:Workspace Overview",
            ["open-resources", "overview-namespace:payments"],
        ),
        ("open-settings", ["settings-back", "setting:Redact secrets"]),
    ] {
        click(cx, handle, page);
        for control in controls {
            tab_to(cx, handle, control);
        }
    }
}

#[gpui_kit::test]
fn enter_and_space_open_a_detail_tab(cx: &mut TestAppContext) {
    let handle = open(cx, Arc::new(Controlled::default()));
    click(cx, handle, DEPLOYMENT);
    for (key, tab) in [("enter", "show-yaml"), ("space", "show-events")] {
        tab_to(cx, handle, tab);
        press(cx, handle, key);
        let selected = step(cx, handle, |window, _| window.find(tab).selected());
        assert_eq!(selected, Some(true), "{key} on {tab}");
    }
}

#[gpui_kit::test]
fn a_popover_keeps_tab_inside_and_gives_focus_back(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::with_forwards());
    // Puts the update control in the header.
    backend
        .shell
        .unpublished_release
        .store(true, Ordering::SeqCst);
    let handle = open(cx, backend);
    for (trigger, inside) in [
        ("namespace-picker", "namespace-options"),
        ("kinds-picker", "kind-options"),
        // These open on the press of the mouse button, which Enter is not.
        ("live-status", "refresh"),
        ("header-update", "header-update-check"),
        ("live-sessions", "live-session-list"),
    ] {
        tab_to(cx, handle, trigger);
        press(cx, handle, "enter");
        assert!(drawn(cx, handle, inside), "Enter did not open {trigger}");
        for _ in 0..30 {
            let stop = press(cx, handle, "tab");
            assert!(
                ![trigger, "open-palette", "collapse-sidebar", DEPLOYMENT].contains(&stop.as_str()),
                "Tab left {trigger}'s popover for {stop}"
            );
        }
        assert_eq!(press(cx, handle, "escape"), trigger);
        cx.background_executor
            .advance_clock(std::time::Duration::from_secs(1));
        assert!(!drawn(cx, handle, inside), "Escape did not close {trigger}");
    }
}

#[gpui_kit::test]
fn argo_options_open_from_the_keyboard_and_return_focus(cx: &mut TestAppContext) {
    let handle = super::argo::open_argo(cx, Arc::new(Controlled::default()));
    for (trigger, panel, key) in [
        ("argo-refresh-options", "argo-refresh-panel", "enter"),
        ("argo-sync-options", "argo-sync-panel", "space"),
    ] {
        tab_to(cx, handle, trigger);
        press(cx, handle, key);
        assert!(drawn(cx, handle, panel), "{key} did not open {trigger}");
        assert_eq!(press(cx, handle, "escape"), trigger);
        cx.background_executor
            .advance_clock(std::time::Duration::from_secs(1));
        assert!(!drawn(cx, handle, panel));
    }
}

#[gpui_kit::test]
fn the_launcher_keeps_tab_inside(cx: &mut TestAppContext) {
    let handle = open(cx, Arc::new(Controlled::default()));
    tab_to(cx, handle, "header-workspaces");
    press(cx, handle, "enter");
    assert!(drawn(cx, handle, "launcher-settings"));
    tab_to(cx, handle, "launcher-settings");
    let stops = walk(cx, handle, "launcher-settings", "tab");
    assert!(stops.iter().any(|stop| stop == "workspace-context"));
    for behind in ["header-workspaces", "header-update", "open-settings"] {
        assert!(!stops.iter().any(|stop| stop == behind), "{stops:?}");
    }
}

#[gpui_kit::test]
fn shortcuts_work_after_the_focused_button_leaves(cx: &mut TestAppContext) {
    let handle = open(cx, Arc::new(Controlled::default()));
    click(cx, handle, DEPLOYMENT);
    // The close button brings its own focus handle, so it has no name here.
    tab_to(cx, handle, "detail-resize");
    press(cx, handle, "tab");
    press(cx, handle, "enter");
    assert!(!drawn(cx, handle, "close-detail"));
    // Escape goes through the shell's key handler, which only sees keys that
    // something inside the shell receives.
    click(cx, handle, "namespace-picker");
    assert!(drawn(cx, handle, "namespace-options"));
    press(cx, handle, "escape");
    cx.background_executor
        .advance_clock(std::time::Duration::from_secs(1));
    assert!(!drawn(cx, handle, "namespace-options"));
}

#[gpui_kit::test]
fn enter_in_the_palette_presses_the_focused_button(cx: &mut TestAppContext) {
    let handle = open(cx, Arc::new(Controlled::default()));
    click(cx, handle, "open-palette");
    step(cx, handle, |window, cx| window.input("zzzz", cx));
    cx.background_executor
        .advance_clock(std::time::Duration::from_secs(1));
    tab_to(cx, handle, "palette-reset");
    press(cx, handle, "enter");
    assert!(!drawn(cx, handle, "palette-empty"));
    assert!(drawn(cx, handle, "palette-list"), "the palette closed");
}

#[gpui_kit::test]
fn tab_scrolls_the_focused_control_into_view(cx: &mut TestAppContext) {
    let handle = open(cx, Arc::new(Controlled::default()));
    click(cx, handle, "open-settings");
    let mut scrolled = 0;
    tab_to(cx, handle, "open-settings");
    let mut stops = Vec::new();
    loop {
        let stop = press(cx, handle, "tab");
        if stop == "open-settings" || stops.len() >= PASSES {
            break;
        }
        step(cx, handle, |window, cx| {
            let Some(id) = kubecove_gpui::focused_control(window, cx) else {
                return;
            };
            let page = window.find("page").bounds();
            let Some(control) = window
                .elements()
                .into_iter()
                .find(|element| element.path().last() == Some(&id))
                .map(|element| element.bounds())
            else {
                return;
            };
            if control.left() < page.left() || control.top() < page.top() - control.size.height {
                return;
            }
            assert!(
                control.top() >= page.top() - px(0.5)
                    && control.bottom() <= page.bottom() + px(0.5),
                "{id} is out of view: {control:?} in {page:?}"
            );
            scrolled += 1;
        });
        stops.push(stop);
    }
    assert!(scrolled > 20, "{stops:?}");
}

#[gpui_kit::test]
fn escape_leaves_the_yaml_editor(cx: &mut TestAppContext) {
    let handle = open(cx, Arc::new(Controlled::default()));
    click(cx, handle, DEPLOYMENT);
    click(cx, handle, "show-yaml");
    click(cx, handle, "edit-draft");
    click(cx, handle, "yaml-editor");
    let editor = step(cx, handle, |window, cx| window.focused(cx)).expect("the editor has focus");
    press(cx, handle, "tab");
    let after_tab = step(cx, handle, |window, cx| window.focused(cx));
    assert_eq!(after_tab.as_ref(), Some(&editor), "Tab no longer indents");
    press(cx, handle, "escape");
    let left = step(cx, handle, |window, cx| window.focused(cx));
    assert_ne!(left, Some(editor));
}

fn settle(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.background_executor
        .advance_clock(std::time::Duration::from_secs(1));
    step(cx, handle, |_, _| ());
}

/// Focuses the search field, then lets an update offer open by itself. Returns
/// what had focus.
fn offered(cx: &mut TestAppContext) -> (AnyWindowHandle, Option<gpui_kit::FocusHandle>) {
    let backend = Arc::new(Controlled::default());
    let (answer, pending) = tokio::sync::oneshot::channel();
    *backend.shell.update_pending.lock().unwrap() = Some(pending);
    let release = &backend.shell.unpublished_release;
    release.store(true, Ordering::SeqCst);
    let handle = open(cx, backend);
    click(cx, handle, "search");
    let search = step(cx, handle, |window, cx| window.focused(cx));
    assert!(!drawn(cx, handle, "header-update-later"));
    answer.send(()).unwrap();
    settle(cx, handle);
    assert!(drawn(cx, handle, "header-update-later"));
    (handle, search)
}

#[gpui_kit::test]
fn an_update_offer_leaves_the_keyboard_alone(cx: &mut TestAppContext) {
    let (handle, search) = offered(cx);
    press(cx, handle, "space");
    settle(cx, handle);
    assert_eq!(step(cx, handle, |window, cx| window.focused(cx)), search);
    assert!(drawn(cx, handle, "header-update-later"), "it was dismissed");
    // The palette opens over it, and Escape closes the palette first.
    press(cx, handle, "ctrl-k");
    settle(cx, handle);
    step(cx, handle, |window, cx| window.press("escape", cx));
    settle(cx, handle);
    assert!(!drawn(cx, handle, "palette-list"));
    assert!(drawn(cx, handle, "header-update-later"));
    assert_eq!(step(cx, handle, |window, cx| window.focused(cx)), search);
}

#[gpui_kit::test]
fn closing_an_update_offer_gives_focus_back(cx: &mut TestAppContext) {
    let (handle, search) = offered(cx);
    click(cx, handle, "header-update-later");
    settle(cx, handle);
    assert!(!drawn(cx, handle, "header-update-later"));
    assert_eq!(step(cx, handle, |window, cx| window.focused(cx)), search);

    for key in ["enter", "escape"] {
        let (handle, _) = offered(cx);
        // The offer comes after the page, so its last control is the one to go back to.
        let mut last = focused(cx, handle);
        loop {
            let stop = press(cx, handle, "tab");
            if stop.starts_with("header-update-") {
                break;
            }
            last = Some(stop);
        }
        tab_to(cx, handle, "header-update-later");
        step(cx, handle, |window, cx| window.press(key, cx));
        settle(cx, handle);
        assert!(!drawn(cx, handle, "header-update-later"), "{key}");
        assert_eq!(focused(cx, handle), last, "{key}");
    }
}

#[gpui_kit::test]
fn the_palette_gives_focus_back(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    *backend.sessions.exec_output.lock().unwrap() = Some("ready".into());
    let handle = super::session_controls::pod(cx, backend);
    click(cx, handle, "exec-terminal");
    let terminal = step(cx, handle, |window, cx| window.focused(cx));
    press(cx, handle, "ctrl-k");
    settle(cx, handle);
    step(cx, handle, |window, cx| window.press("escape", cx));
    settle(cx, handle);
    assert!(!drawn(cx, handle, "palette-list"));
    assert_eq!(step(cx, handle, |window, cx| window.focused(cx)), terminal);

    // The control it came from leaves with its page.
    let handle = open(cx, Arc::new(Controlled::default()));
    tab_to(cx, handle, "health:Total");
    press(cx, handle, "ctrl-k");
    step(cx, handle, |window, cx| {
        window.input("workspace overview", cx)
    });
    settle(cx, handle);
    step(cx, handle, |window, cx| window.press("enter", cx));
    settle(cx, handle);
    assert!(drawn(cx, handle, "open-resources"));
    assert!(focused(cx, handle).is_some(), "nothing has focus");
}

#[gpui_kit::test]
fn the_palette_closes_an_open_popover(cx: &mut TestAppContext) {
    let handle = open(cx, Arc::new(Controlled::default()));
    tab_to(cx, handle, "namespace-picker");
    press(cx, handle, "enter");
    assert!(drawn(cx, handle, "namespace-options"));
    press(cx, handle, "ctrl-k");
    settle(cx, handle);
    step(cx, handle, |window, cx| window.press("escape", cx));
    settle(cx, handle);
    assert!(!drawn(cx, handle, "namespace-options"));
    assert_eq!(focused(cx, handle).as_deref(), Some("namespace-picker"));

    cx.simulate_window_resize(handle, size(px(900.), px(900.)));
    settle(cx, handle);
    tab_to(cx, handle, "open-navigation");
    press(cx, handle, "enter");
    settle(cx, handle);
    assert!(drawn(cx, handle, "navigation-panel"));
    press(cx, handle, "ctrl-k");
    settle(cx, handle);
    assert!(!drawn(cx, handle, "navigation-panel"));
    step(cx, handle, |window, cx| window.press("escape", cx));
    settle(cx, handle);
    assert!(!drawn(cx, handle, "palette-list"));
    assert_eq!(focused(cx, handle).as_deref(), Some("open-navigation"));
}

#[gpui_kit::test]
fn escape_stays_with_the_open_sessions(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    *backend.sessions.exec_output.lock().unwrap() = Some("ready".into());
    let handle = super::session_controls::pod(cx, backend);
    click(cx, handle, "header-workspaces");
    settle(cx, handle);
    assert!(drawn(cx, handle, "exec-leave-dialog"));
    // The palette would leave focus behind the dialog.
    press(cx, handle, "ctrl-k");
    settle(cx, handle);
    assert!(!drawn(cx, handle, "palette-list"));
    step(cx, handle, |window, cx| window.press("escape", cx));
    settle(cx, handle);
    assert!(!drawn(cx, handle, "exec-leave-dialog"));
    assert!(drawn(cx, handle, "exec-terminal"), "the session ended");
    assert!(!drawn(cx, handle, "launcher"));
}

#[gpui_kit::test]
fn one_press_acts_once_on_the_map(cx: &mut TestAppContext) {
    let handle = open(cx, Arc::new(Controlled::default()));
    let grid = |cx: &mut TestAppContext| {
        step(cx, handle, |window, _| {
            window.find("map-grid").label().map(str::to_owned)
        })
    };
    let before = grid(cx);
    tab_to(cx, handle, "map-grid");
    for key in ["enter", "space"] {
        let shown = grid(cx);
        press(cx, handle, key);
        assert_ne!(grid(cx), shown, "{key}");
    }
    assert_eq!(grid(cx), before);
    // At the limit the button is disabled and keeps focus.
    let zoom = |cx: &mut TestAppContext| {
        step(cx, handle, |window, _| {
            window.find("map-viewport").value().map(str::to_owned)
        })
    };
    tab_to(cx, handle, "map-zoom-in");
    let mut last = zoom(cx);
    loop {
        press(cx, handle, "enter");
        let next = zoom(cx);
        if next == last {
            break;
        }
        last = next;
    }
    assert_eq!(focused(cx, handle).as_deref(), Some("map-zoom-in"));
    assert_eq!(press(cx, handle, "tab"), "map-zoom-out");
}

/// Checks that the focused control lies inside the scroll area `area`.
fn in_view(cx: &mut TestAppContext, handle: AnyWindowHandle, area: &'static str) {
    step(cx, handle, |window, cx| {
        let id = kubecove_gpui::focused_control(window, cx).unwrap();
        let area = window.find(area).bounds();
        let elements = window.elements();
        let control = elements.iter().find(|item| item.path().last() == Some(&id));
        let control = control.unwrap().bounds();
        assert!(
            control.top() >= area.top() - px(0.5) && control.bottom() <= area.bottom() + px(0.5),
            "{id}: {control:?} is not in {area:?}"
        );
    });
}

// Failure mode: the list has no room left to scroll, and the page around it stays where it is.
#[gpui_kit::test]
fn tab_scrolls_the_page_around_a_virtual_list(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend.pages.incidents.store(10, Ordering::SeqCst);
    let handle = open(cx, backend);
    click(cx, handle, "nav:Incidents");
    for height in [700., 600.] {
        cx.simulate_window_resize(handle, size(px(1440.), px(height)));
        settle(cx, handle);
        // The first walk leaves the list at its end, where Shift+Tab enters it.
        tab_to(cx, handle, "collapse-sidebar");
        for key in ["shift-tab", "tab"] {
            let mut cards = std::collections::BTreeSet::new();
            loop {
                let stop = press(cx, handle, key);
                if stop == "collapse-sidebar" {
                    break;
                }
                if stop.starts_with("incident:") || stop.starts_with("incident-copy:") {
                    in_view(cx, handle, "page");
                    cards.insert(stop);
                }
            }
            assert_eq!(cards.len(), 24, "{key} at height {height}: {cards:?}");
        }
    }
}

#[gpui_kit::test]
fn tab_scrolls_a_virtual_list(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let apps = (0..12).map(|index| {
        let app = serde_json::json!({
            "cluster": "mock-dev", "name": format!("app-{index:02}"), "namespace": "argocd",
            "age": "1d", "project": "default", "resourceNamespaces": ["a"], "sources": [],
            "destinationNamespace": "a", "kind": "Application",
            "healthAssessment": kubecove_lib::models::HealthAssessment::default(),
        });
        serde_json::from_value(app).unwrap()
    });
    *backend.pages.inventory.lock().unwrap() = Some(kubecove_gpui::gitops::GitOpsInventory {
        argo: Some(apps.collect()),
        ..Default::default()
    });
    let handle = open(cx, backend);
    click(cx, handle, "nav:GitOps");
    settle(cx, handle);
    for (key, last) in [("tab", 11), ("shift-tab", 0)] {
        let last = format!("gitops-resources:argoApp:mock-dev:argocd:app-{last:02}");
        let mut reached = false;
        for _ in 0..PASSES {
            let stop = press(cx, handle, key);
            if !stop.starts_with("gitops-resources:") {
                continue;
            }
            in_view(cx, handle, "gitops-list");
            reached = stop == last;
            if reached {
                break;
            }
        }
        assert!(reached, "{key} never reached {last}");
    }
}
