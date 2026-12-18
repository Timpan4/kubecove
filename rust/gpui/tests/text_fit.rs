//! Text-fit checks that need real glyph widths. The parity driver shapes text with GPUI's
//! `NoopTextSystem`, where every glyph is 0.6 em wide, so these checks lay out the
//! browser-mock fixture with the platform text system and the bundled fonts, as
//! `tests/visual.rs` does, in the parity driver's 1440 by 900 window. They read layout
//! bounds and shaped widths only, so they open windows without a GPU renderer and run on
//! CI runners that have no GPU. The `gpui-test` task in `.github/workflows/ci.yml` runs them.
//!
//! ```sh
//! bun e2e/parity/visual/export-fixture.ts e2e/artifacts/text-fit/fixture.json
//! KUBECOVE_PARITY_FIXTURE="$PWD/e2e/artifacts/text-fit/fixture.json" \
//!   cargo test --manifest-path rust/gpui/Cargo.toml --test text_fit
//! ```

fn main() {
    #[cfg(target_os = "linux")]
    text_fit::run();
    #[cfg(not(target_os = "linux"))]
    println!("text_fit: skipped; the headless renderer runs on Linux");
}

// This target uses only the fixture loader, not the live-data and timing controls.
#[cfg(target_os = "linux")]
#[allow(dead_code)]
mod common;

#[cfg(target_os = "linux")]
#[path = "parity/scroll.rs"]
mod parity_scroll;

#[cfg(target_os = "linux")]
mod text_fit {
    use crate::common::Fixture;
    use crate::parity_scroll::reveal;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        AnyWindowHandle, AppContext, Bounds, Font, FontWeight, HeadlessAppContext, Pixels, TextRun,
        WindowBounds, WindowOptions, px, size,
    };
    use kubecove_gpui::{
        Inspector,
        assets::AppAssets,
        theme::{SANS, SM_FONT_SIZE, XS_FONT_SIZE},
    };
    use std::{path::Path, sync::Arc};

    /// The resources page of a new client on the mock workspace, with the bundled fonts.
    fn open(fixture: &Path) -> (HeadlessAppContext, AnyWindowHandle) {
        let backend = Arc::new(Fixture::load(fixture));
        let mut cx = HeadlessAppContext::with_platform(
            gpui_kit::platform::current_platform(true).text_system(),
            Arc::new(AppAssets),
            || Ok(None),
        );
        cx.update(|cx| {
            gpui_kit::init(cx);
            kubecove_gpui::init(cx).expect("fonts load");
        });
        let opening = cx.update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: Default::default(),
                        size: size(px(1440.), px(900.)),
                    })),
                    focus: false,
                    show: false,
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    cx.new(|cx| {
                        Inspector::new(backend, window, cx).with_saved_workspace(
                            "Parity mock workspace",
                            "mock-dev",
                            cx,
                        )
                    })
                },
            )
        });
        cx.run_until_parked();
        let (handle, _) = futures::FutureExt::now_or_never(opening)
            .expect("window opened")
            .unwrap();
        act(&mut cx, handle, |window, cx| {
            window.click("open-resources", cx)
        });
        (cx, handle)
    }

    fn act<T>(
        cx: &mut HeadlessAppContext,
        handle: AnyWindowHandle,
        action: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::App) -> T,
    ) -> T {
        let result = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                action(window, cx)
            })
            .unwrap();
        cx.run_until_parked();
        result
    }

    fn search(cx: &mut HeadlessAppContext, handle: AnyWindowHandle, value: &str) {
        act(cx, handle, |window, cx| {
            window.click("search", cx);
            window.input(value, cx);
        });
    }

    fn shaped_width(
        window: &mut gpui_kit::Window,
        text: &str,
        font: Font,
        font_size: f32,
    ) -> Pixels {
        let run = TextRun {
            len: text.len(),
            font,
            color: gpui_kit::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_line(text.to_owned().into(), px(font_size), &[run], None)
            .width
    }

    /// Whether `text` at `font_size` shows in full in a text box `box_width` wide.
    ///
    /// GPUI truncates text only when its shaped width exceeds the width the box is measured
    /// at. Layout then snaps box edges to device pixels, which can make the reported box up
    /// to one device pixel narrower than that measured width (see the pixel-snapping notes in
    /// `gpui-fast`'s `taffy.rs`), so the check allows that one pixel.
    fn shows_in_full(
        window: &mut gpui_kit::Window,
        text: &str,
        font_size: f32,
        box_width: Pixels,
    ) -> Result<(), String> {
        let width = shaped_width(window, text, gpui_kit::font(SANS), font_size);
        let snapping = px(1. / window.scale_factor());
        if width <= box_width + snapping {
            Ok(())
        } else {
            Err(format!(
                "{text:?} is {width:?} wide in a {box_width:?} box, so it ends in an ellipsis"
            ))
        }
    }

    /// The number of lines `text` at `font_size`, `line_height` per line, wraps to in a text
    /// box `bounds`, when the box is that many lines tall, so no line is clipped. The wrap
    /// width and the height each allow the one device pixel of `shows_in_full`.
    fn wraps_in_full(
        window: &mut gpui_kit::Window,
        text: &str,
        font_size: f32,
        line_height: f32,
        bounds: Bounds<Pixels>,
    ) -> Result<usize, String> {
        let run = TextRun {
            len: text.len(),
            font: gpui_kit::font(SANS),
            color: gpui_kit::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let snapping = px(1. / window.scale_factor());
        let lines = window
            .text_system()
            .shape_text(
                text.to_owned().into(),
                px(font_size),
                &[run],
                Some(bounds.size.width + snapping),
                None,
            )
            .map_err(|error| format!("{text:?} did not shape: {error}"))?;
        let count: usize = lines
            .iter()
            .map(|line| line.wrap_boundaries().len() + 1)
            .sum();
        let height = px(line_height) * count as f32;
        if bounds.size.height + snapping >= height && bounds.size.height <= height + snapping {
            Ok(count)
        } else {
            Err(format!(
                "{text:?} wraps to {count} lines, {height:?} tall, in a {:?} box",
                bounds.size
            ))
        }
    }

    /// The Kind column fits "Deployment" without an ellipsis.
    fn deployment_kind_fits(fixture: &Path) {
        let (mut cx, handle) = open(fixture);
        act(&mut cx, handle, |window, cx| {
            window.click("grouping:Owner", cx)
        });
        search(&mut cx, handle, "argocd-server");
        act(&mut cx, handle, |window, _| {
            let value = window
                .find("value:Kind:resource:Deployment:argocd:argocd-server:mock-dev")
                .bounds();
            if let Err(problem) =
                shows_in_full(window, "Deployment", SM_FONT_SIZE, value.size.width)
            {
                panic!("Kind column: {problem}");
            }
        });
    }

    /// Clicks the element labeled `label` inside `scope`.
    fn click_label(
        window: &mut gpui_kit::Window,
        scope: &'static str,
        label: &str,
        cx: &mut gpui_kit::App,
    ) {
        let target = window.within(scope).find_by_label(label);
        let id = target
            .path()
            .last()
            .expect("labeled element has an ID")
            .clone();
        window.click(id, cx);
    }

    /// With admin@solid-k8s added to the workspace, the Context column fits
    /// "admin@solid-k8s", the longest fixture context name, without an ellipsis.
    fn context_column_fits(fixture: &Path) {
        let (mut cx, handle) = open(fixture);
        act(&mut cx, handle, |window, cx| {
            window.click("header-workspaces", cx)
        });
        act(&mut cx, handle, |window, cx| {
            if window.try_find("exec-leave-confirm").is_some() {
                window.click("exec-leave-confirm", cx);
            }
        });
        act(&mut cx, handle, |window, cx| {
            click_label(window, "launcher-body", "Edit Parity mock workspace", cx)
        });
        act(&mut cx, handle, |window, cx| {
            window.click("workspace-group:admin@solid-k8s", cx)
        });
        act(&mut cx, handle, |window, cx| {
            window.click("workspace-create", cx)
        });
        act(&mut cx, handle, |window, cx| {
            click_label(window, "launcher-body", "Open Parity mock workspace", cx)
        });
        act(&mut cx, handle, |window, cx| {
            if window.try_find("resources").is_none() {
                window.click("open-resources", cx);
            }
        });
        search(&mut cx, handle, "edge-relay");
        act(&mut cx, handle, |window, _| {
            let value = window
                .find("value:Context:resource:Deployment:platform:edge-relay:admin@solid-k8s")
                .bounds();
            if let Err(problem) =
                shows_in_full(window, "admin@solid-k8s", SM_FONT_SIZE, value.size.width)
            {
                panic!("Context column: {problem}");
            }
        });
    }

    /// With the detail panel open on a multi-container Pod, the live Logs status reads in full
    /// beside the container picker.
    fn live_log_status_shows_in_full(fixture: &Path) {
        let (mut cx, handle) = open(fixture);
        search(&mut cx, handle, "argocd-dex-server");
        act(&mut cx, handle, |window, cx| {
            window.click(
                "resource:Pod:argocd:argocd-dex-server-6d7f9c5b8-q4w2n:mock-dev",
                cx,
            )
        });
        act(&mut cx, handle, |window, cx| window.click("show-logs", cx));
        act(&mut cx, handle, |window, _| {
            let status = window.find("log-status");
            let label = status.label().unwrap_or_default().to_owned();
            assert!(label.starts_with("Live · "), "log status is {label:?}");
            for id in ["log-status-state", "log-status-count"] {
                let part = window.find(id);
                let text = part.label().unwrap_or_default().to_owned();
                if let Err(problem) =
                    shows_in_full(window, &text, XS_FONT_SIZE, part.bounds().size.width)
                {
                    panic!("Log status {label:?}: {problem}");
                }
            }
        });
    }

    /// On the RBAC page, the amber notice that a manual ServiceAccount needs a namespace
    /// stays inside the verifier card's column and is as tall as its wrapped lines, with the
    /// steps of the `rbac.service-account-namespace-required` parity scenario.
    fn rbac_namespace_notice_wraps(fixture: &Path) {
        let (mut cx, handle) = open(fixture);
        act(&mut cx, handle, |window, cx| window.click("nav:RBAC", cx));
        act(&mut cx, handle, |window, cx| {
            reveal(window, "page", "rbac-category:Roles", cx);
            window.click("rbac-category:Roles", cx);
        });
        act(&mut cx, handle, |window, cx| {
            let card = window
                .within("rbac-queue")
                .find_by_label("Role/payments-reader");
            let Some(gpui_kit::ElementId::Name(id)) = card.path().last().cloned() else {
                panic!("RBAC queue cards have named IDs");
            };
            reveal(window, "page", &id, cx);
            window.click(id.to_string(), cx);
        });
        act(&mut cx, handle, |window, cx| {
            reveal(window, "page", "rbac-identity-sa", cx);
            window.click("rbac-identity-sa", cx);
        });
        act(&mut cx, handle, |window, cx| {
            reveal(window, "page", "rbac-identity-name", cx);
            window.click("rbac-identity-name", cx);
            window.press("secondary-a", cx);
            window.input("deployer", cx);
        });
        act(&mut cx, handle, |window, cx| {
            reveal(window, "page", "rbac-identity-namespace", cx);
            window.click("rbac-identity-namespace", cx);
            window.press("secondary-a", cx);
            window.press("backspace", cx);
        });
        act(&mut cx, handle, |window, _| {
            let notice = window.find("rbac-namespace-required");
            let text = notice.label().unwrap_or_default().to_owned();
            assert_eq!(text, "Enter the ServiceAccount namespace to verify.");
            let bounds = notice.bounds();
            // The Verify button is `w-full` in the same column as the notice.
            let column = window.find("rbac-verify").bounds();
            let snapping = px(1. / window.scale_factor());
            assert!(
                bounds.left() + snapping >= column.left()
                    && bounds.right() <= column.right() + snapping,
                "RBAC namespace notice {bounds:?} runs past its column {column:?}"
            );
            // `ui::xs` sets a 16px line height.
            match wraps_in_full(window, &text, XS_FONT_SIZE, 16., bounds) {
                Ok(lines) => println!(
                    "text_fit rbac-namespace-notice: {lines} line(s) in a {:?} wide box",
                    bounds.size.width
                ),
                Err(problem) => panic!("RBAC namespace notice: {problem}"),
            }
        });
    }

    fn compact_aggregate_headline_fits(fixture: &Path) {
        let (mut cx, handle) = open(fixture);
        for id in [
            "open-settings",
            "settings-section:Appearance",
            "setting-option:Log layout:One line",
            "settings-back",
        ] {
            act(&mut cx, handle, |window, cx| window.click(id, cx));
        }
        search(&mut cx, handle, "payments-api");
        act(&mut cx, handle, |window, cx| {
            window.click("resource:Deployment:payments:payments-api:mock-dev", cx)
        });
        act(&mut cx, handle, |window, cx| window.click("show-logs", cx));
        act(&mut cx, handle, |window, _| {
            let source = window.find(("log-source", 0usize));
            let headline = window.find(("log-summary", 0usize)).bounds();
            let text = window.find(("log-row", 0usize)).label().unwrap().to_owned();
            assert_eq!(text, "boot payments-api");
            let source_bounds = source.bounds();
            let source_text = source.label().unwrap().to_owned();
            let source_width = shaped_width(
                window,
                &source_text,
                gpui_kit::font(kubecove_gpui::theme::MONO),
                10.5,
            );
            assert!(source_width > source_bounds.size.width);
            let mut font = gpui_kit::font(SANS);
            font.weight = FontWeight::MEDIUM;
            let width = shaped_width(window, &text, font, 12.);
            assert!(source_bounds.right() <= headline.left());
            assert!(
                width <= headline.size.width,
                "headline is {width:?} wide in a {:?} box",
                headline.size.width
            );
        });
    }

    pub fn run() {
        let Some(fixture) = std::env::var_os("KUBECOVE_PARITY_FIXTURE") else {
            println!(
                "text_fit: skipped; export a fixture with `bun e2e/parity/visual/export-fixture.ts <path>` and set KUBECOVE_PARITY_FIXTURE"
            );
            return;
        };
        let fixture = Path::new(&fixture);
        deployment_kind_fits(fixture);
        println!("text_fit deployment-kind-fits: passed");
        context_column_fits(fixture);
        println!("text_fit context-column-fits: passed");
        live_log_status_shows_in_full(fixture);
        println!("text_fit live-log-status-shows-in-full: passed");
        compact_aggregate_headline_fits(fixture);
        println!("text_fit compact-aggregate-headline-fits: passed");
        rbac_namespace_notice_wraps(fixture);
        println!("text_fit rbac-namespace-notice-wraps: passed");
    }
}
