// Without this, Windows opens a console window beside the app. Debug builds keep the console.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gpui_kit::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
#[cfg(not(feature = "e2e"))]
use kubecove_gpui::backend::settings_integrations::config_directory;
use kubecove_gpui::{
    Inspector,
    assets::AppAssets,
    backend::{DesktopBackend, NativeBackend},
    crash_log,
};
use std::sync::Arc;

/// The packager `identifier` in `Cargo.toml`. The window reports it as its
/// Wayland app ID and X11 `WM_CLASS`.
const APP_ID: &str = "com.timpan.kubecove";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    kubecove_gpui::malloc::tune();
    // The app has no console, so Windows would open one for each kubeconfig `exec` plugin.
    // kube-rs hides it only when this is set: https://github.com/kube-rs/kube/issues/1901
    #[cfg(windows)]
    // SAFETY: no other thread has started.
    unsafe {
        std::env::set_var("KUBE_RS_UNSTABLE_CREATE_NO_WINDOW", "1");
    }
    // The E2E checks come first, before any storage, network or window (ADR 0035).
    #[cfg(feature = "e2e")]
    let (automation, local) = {
        let startup = kubecove_gpui::automation::Startup::from_env()?;
        let local = NativeBackend::with_settings_directory(startup.data_dir().to_path_buf())?;
        (startup.listen()?, local)
    };
    #[cfg(not(feature = "e2e"))]
    if std::env::var("KUBECOVE_E2E").as_deref() == Ok("1") {
        return Err("KUBECOVE_E2E=1 requires the e2e Cargo feature".into());
    }
    // reqwest is built with `rustls-no-provider`, so a TLS client such as the update check
    // panics unless a provider is installed first. Only the first installation takes effect.
    kubecove_lib::install_tls_provider();
    #[cfg(not(feature = "e2e"))]
    let local = {
        let directory = config_directory()?;
        crash_log::install(&directory);
        let legacy_sessions = directory
            .with_file_name("kubecove-gpui")
            .join("live-sessions.json");
        NativeBackend::with_settings_directory(directory)
            .inspect_err(|error| crash_log::report("Could not start KubeCove", error))?
            .with_legacy_session_file(legacy_sessions)
    };
    let backend = Arc::new(DesktopBackend::new(local));
    gpui_kit::application()
        .with_assets(AppAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            if let Err(error) = kubecove_gpui::init(cx) {
                crash_log::report("Could not load KubeCove fonts", &error);
                cx.quit();
                return;
            }
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
            let opened = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    focus: false,
                    app_id: Some(APP_ID.into()),
                    ..Default::default()
                },
                cx,
                |window, cx| {
                    window.set_window_title("KubeCove");
                    cx.new(|cx| Inspector::new(backend, window, cx))
                },
            );
            cx.spawn(async move |cx| match opened.await {
                #[cfg(feature = "e2e")]
                Ok((window, _)) => cx.update(|cx| automation.attach(window, cx)),
                #[cfg(not(feature = "e2e"))]
                Ok(_) => {}
                Err(error) => {
                    crash_log::report("Could not open KubeCove", &error);
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    Ok(())
}
