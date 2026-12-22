use gpui_kit::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
#[cfg(not(feature = "e2e"))]
use kubecove_gpui::backend::settings_integrations::config_directory;
use kubecove_gpui::{
    Inspector,
    assets::AppAssets,
    backend::{DesktopBackend, NativeBackend},
};
use std::sync::Arc;

/// The packager `identifier` in `Cargo.toml`. The window reports it as its
/// Wayland app ID and X11 `WM_CLASS`.
const APP_ID: &str = "com.timpan.kubecove";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tune_malloc();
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
        let legacy_sessions = directory
            .with_file_name("kubecove-gpui")
            .join("live-sessions.json");
        NativeBackend::with_settings_directory(directory)?.with_legacy_session_file(legacy_sessions)
    };
    let backend = Arc::new(DesktopBackend::new(local));
    gpui_kit::application()
        .with_assets(AppAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            if let Err(error) = kubecove_gpui::init(cx) {
                eprintln!("Could not load KubeCove fonts: {error}");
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
                    eprintln!("Could not open KubeCove: {error}");
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
        });
    Ok(())
}

/// Keeps glibc from holding on to memory the client has freed. Allocating threads get their own
/// arenas, up to eight per core, and freed per-frame buffers stay resident in each. Two arenas
/// measured 691 MiB PSS at 10,000 Pods against 799 MiB with the default (GPUI cost map item 8).
///
/// Freeing a mapped buffer also raises the size from which glibc maps buffers, up to 32 MiB, so
/// later row and response buffers land in the heap and stay there. Setting the threshold turns
/// that adjustment off. Heap and anonymous memory after a 10,000-event watch burst fell from
/// 330 MiB to 260 MiB.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn tune_malloc() {
    /// `M_ARENA_MAX` and `M_MMAP_THRESHOLD` in glibc's `malloc.h`.
    const M_ARENA_MAX: std::ffi::c_int = -8;
    const M_MMAP_THRESHOLD: std::ffi::c_int = -3;
    unsafe extern "C" {
        fn mallopt(param: std::ffi::c_int, value: std::ffi::c_int) -> std::ffi::c_int;
    }
    // SAFETY: mallopt only sets allocator tunables, and it runs before any other thread starts.
    unsafe {
        mallopt(M_ARENA_MAX, 2);
        mallopt(M_MMAP_THRESHOLD, 1 << 20);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn tune_malloc() {}
