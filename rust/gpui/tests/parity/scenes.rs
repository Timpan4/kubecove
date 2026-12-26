//! Pictures of the shared scenarios for a design review, taken by
//! `bun scripts/scenario-scenes.ts`. Without its environment the test only reports a skip.
//!
//! The parity run shapes text with `NoopTextSystem` and draws nothing. This walk runs the same
//! steps through the same runner in an app that has the platform text system, the bundled fonts
//! and a GPU renderer, as `tests/visual.rs` does. Real glyph widths can move things, so a
//! scenario that passes parity can stop here. The report then names the step.

use super::*;
use gpui_kit::HeadlessAppContext;
use kubecove_gpui::assets::AppAssets;
use std::path::PathBuf;

/// The parity runner's context, driving the rendering app. `TestAppContext` has no constructor
/// that takes a renderer, but its app and executors are public. The parity drivers do not use
/// the helpers that still reach its first platform, such as prompts and opened URLs.
fn rendering_context(headless: &HeadlessAppContext) -> TestAppContext {
    let mut cx = TestAppContext::single();
    cx.app = headless.app.clone();
    cx.background_executor = headless.background_executor.clone();
    cx.foreground_executor = headless.foreground_executor.clone();
    cx.dispatcher = headless
        .background_executor
        .dispatcher()
        .as_test()
        .expect("the headless app has a test dispatcher")
        .clone();
    cx
}

/// Ends the control, map and overlay motion, as `capture` in `tests/visual.rs` does, and saves
/// the window.
fn capture(cx: &mut TestAppContext, handle: AnyWindowHandle, path: &Path) {
    cx.run_until_parked();
    let inspector = |window: &gpui_kit::Window, cx: &gpui_kit::App| {
        let root = gpui_kit::base::Root::read(window, cx).view().clone();
        root.downcast::<Inspector>()
            .expect("the Inspector is the window's content")
    };
    cx.update_window(handle, |_, window, cx| {
        inspector(window, cx).update(cx, |inspector, cx| inspector.finish_map_transition(cx));
        kubecove_gpui::control_motion::Moving::finish(cx);
    })
    .unwrap();
    // The first frame measures the map's viewport and starts an overlay's enter motion.
    for _ in 0..2 {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            inspector(window, cx).update(cx, |inspector, cx| inspector.finish_overlay_motion(cx));
        })
        .unwrap();
        cx.run_until_parked();
    }
    let image = cx
        .update_window(handle, |_, window, _| window.render_to_image())
        .unwrap()
        .expect("offscreen rendering must be available");
    image.save(path).unwrap();
}

/// The step the runner last recorded for `id`, or 0 when it stopped before its first step.
fn last_step(artifacts: &OsString, id: &str) -> usize {
    fs::read_to_string(Path::new(artifacts).join(artifact_name("gpui-progress", "txt")))
        .ok()
        .and_then(|line| {
            let step = line.strip_prefix(id)?.strip_prefix(" step ")?;
            step.split_once(':')?.0.parse().ok()
        })
        .unwrap_or(0)
}

fn walk(scenario: &Value, out: &OsString, fixture: &OsString) -> Value {
    let id = string(scenario, "id");
    let steps = scenario["steps"].as_array().unwrap();
    let picture = |step: usize| -> PathBuf { Path::new(out).join(format!("gpui-{id}-{step}.png")) };
    // Declared before `cx`, so it shuts the app down after `cx` releases it.
    let mut headless = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(AppAssets),
        gpui_kit::platform::current_headless_renderer,
    );
    headless.update(|cx| {
        gpui_kit::init(cx);
        kubecove_gpui::init(cx).expect("fonts load");
    });
    let mut cx = rendering_context(&headless);
    let mut window = None;
    let mut pictures = Vec::new();
    // The first step that has not finished. The runner's progress file names a later one only
    // when startup steps came first.
    let mut reached = 0;
    let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| {
        let mut after_step = |cx: &mut TestAppContext, handle, index: usize| {
            reached = index + 1;
            if string(&steps[index], "action").starts_with("expect") || index + 1 == steps.len() {
                capture(cx, handle, &picture(index));
                pictures.push(index);
            }
        };
        run_scenario(
            &mut cx,
            scenario,
            out,
            fixture,
            &mut window,
            &mut after_step,
        )
    }));
    let Err(payload) = outcome else {
        return json!({"id": id, "status": "passed", "pictures": pictures});
    };
    let failed = reached.max(last_step(out, id)).min(steps.len() - 1);
    if let Some(open) = window {
        let taken = std::panic::catch_unwind(AssertUnwindSafe(|| {
            capture(&mut cx, open, &picture(failed));
        }));
        if taken.is_ok() && !pictures.contains(&failed) {
            pictures.push(failed);
        }
        let _ = cx.update_window(open, |_, window, _| window.remove_window());
        cx.run_until_parked();
    }
    json!({
        "id": id,
        "status": "failed",
        "failedStep": failed,
        "error": failure_message(out, payload),
        "pictures": pictures,
    })
}

#[test]
fn scenario_scenes() {
    let (Some(fixture), Some(out)) = (
        std::env::var_os("KUBECOVE_PARITY_FIXTURE"),
        std::env::var_os("KUBECOVE_SCENES_OUT"),
    ) else {
        println!("scenes: skipped; run `bun scripts/scenario-scenes.ts`");
        return;
    };
    let prefixes = std::env::var("KUBECOVE_SCENES_PREFIXES").unwrap_or_default();
    let prefixes: Vec<&str> = prefixes
        .split(',')
        .map(str::trim)
        .filter(|prefix| !prefix.is_empty())
        .collect();
    fs::create_dir_all(&out).unwrap();
    let mut results = Vec::new();
    let selected = scenarios().into_iter().filter(|scenario| {
        let id = string(scenario, "id");
        prefixes.is_empty() || prefixes.iter().any(|prefix| id.starts_with(prefix))
    });
    for (index, scenario) in selected.enumerate() {
        if claim(&out, index) {
            results.push(walk(&scenario, &out, &fixture));
        }
    }
    fs::write(
        Path::new(&out).join(artifact_name("gpui-scenes", "json")),
        serde_json::to_vec_pretty(&results).unwrap(),
    )
    .unwrap();
}
