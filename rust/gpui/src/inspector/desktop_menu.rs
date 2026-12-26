//! Native macOS commands for KubeCove's single workspace window.
use gpui_kit::{AnyWindowHandle, App, KeyBinding, Menu, MenuItem, Window, actions};

actions!(
    desktop,
    [
        Settings, Hide, HideOthers, ShowAll, Quit, Close, Minimize, FullScreen
    ]
);

pub(super) fn install(
    window: &Window,
    cx: &mut App,
    can_close: impl Fn(&mut Window, &mut App) -> bool + Clone + 'static,
    settings: impl Fn(&mut Window, &mut App) + Clone + 'static,
) {
    let handle = window.window_handle();
    // Closing the last window quits the app. Both commands must honor the
    // same draft and account-save checks as the title bar's close button.
    let close = move |window: &mut Window, cx: &mut App| {
        if can_close(window, cx) {
            window.remove_window();
        }
    };
    cx.on_action(window_action::<Quit>(handle, close.clone()))
        .on_action(window_action::<Close>(handle, close))
        .on_action(window_action::<Settings>(handle, settings))
        .on_action(window_action::<Minimize>(handle, |w, _| {
            w.minimize_window()
        }))
        .on_action(window_action::<FullScreen>(handle, |w, _| {
            w.toggle_fullscreen()
        }))
        .on_action(|_: &Hide, cx| cx.hide())
        .on_action(|_: &HideOthers, cx| cx.hide_other_apps())
        .on_action(|_: &ShowAll, cx| cx.unhide_other_apps());

    cx.bind_keys([
        KeyBinding::new("cmd-,", Settings, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-w", Close, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("ctrl-cmd-f", FullScreen, None),
    ]);
    cx.set_menus([
        Menu::new("KubeCove").items([
            MenuItem::action("Settings…", Settings),
            MenuItem::separator(),
            MenuItem::action("Hide KubeCove", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit KubeCove", Quit),
        ]),
        Menu::new("File").items([MenuItem::action("Close Window", Close)]),
        Menu::new("View").items([MenuItem::action("Toggle Full Screen", FullScreen)]),
        Menu::new("Window").items([MenuItem::action("Minimize", Minimize)]),
    ]);
}

// A keyboard dispatch already borrows the window. Re-enter it after dispatch,
// using its handle so Quit still works when the window is minimized.
fn window_action<A>(
    handle: AnyWindowHandle,
    run: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> impl Fn(&A, &mut App) {
    move |_, cx| {
        let run = run.clone();
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| run(window, cx));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Empty, OwnedMenuItem, TestAppContext};
    use std::{cell::Cell, rc::Rc};

    #[gpui_kit::test]
    fn settings_shortcut_and_quit_menu_reach_the_workspace(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let opened = Rc::new(Cell::new(false));
        let settings = opened.clone();
        let window = cx.add_window(|window, cx| {
            install(window, cx, |_, _| true, move |_, _| settings.set(true));
            Empty
        });
        cx.simulate_keystrokes(window.into(), "cmd-,");
        assert!(opened.get());
        cx.update(|cx| {
            let menus = cx.get_menus().unwrap();
            let quit = menus[0]
                .items
                .iter()
                .find_map(|item| match item {
                    OwnedMenuItem::Action { name, action, .. } if name == "Quit KubeCove" => {
                        Some(action.as_ref())
                    }
                    _ => None,
                })
                .unwrap();
            cx.dispatch_action(quit);
        });
        cx.run_until_parked();
        assert!(cx.update(|cx| cx.windows().is_empty()));
    }

    #[gpui_kit::test]
    fn quit_and_close_respect_the_window_guard(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        for key in ["cmd-q", "cmd-w"] {
            let attempts = Rc::new(Cell::new(0));
            let count = attempts.clone();
            let window = cx.add_window(|window, cx| {
                install(
                    window,
                    cx,
                    move |_, _| {
                        count.set(count.get() + 1);
                        count.get() > 1
                    },
                    |_, _| {},
                );
                Empty
            });
            cx.simulate_keystrokes(window.into(), key);
            assert_eq!(attempts.get(), 1);
            assert_eq!(cx.update(|cx| cx.windows().len()), 1);
            cx.simulate_keystrokes(window.into(), key);
            assert_eq!(attempts.get(), 2);
            assert!(cx.update(|cx| cx.windows().is_empty()));
        }
    }
}
