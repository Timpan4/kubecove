//! Renders the native client offscreen with the browser-mock fixture so its
//! screenshots can be compared with the web frontend's. Driven by
//! `scripts/gpui-visual.ts`; without its environment the test only reports a skip.

fn main() {
    #[cfg(target_os = "linux")]
    visual::run();
    #[cfg(not(target_os = "linux"))]
    println!("visual: skipped; the capture driver runs on Linux");
}

#[cfg(target_os = "linux")]
mod common;

#[cfg(target_os = "linux")]
#[path = "parity/scroll.rs"]
mod parity_scroll;

// This target uses only the kind-picker lookups, not the other parity helpers.
#[cfg(target_os = "linux")]
#[allow(dead_code)]
#[path = "parity/locate.rs"]
mod parity_locate;

#[cfg(target_os = "linux")]
mod visual {
    #[path = "gallery.rs"]
    mod gallery;
    use crate::common::Fixture;
    use crate::{parity_locate, parity_scroll};
    use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
    use gpui_kit::{
        AnyWindowHandle, AppContext, Bounds, HeadlessAppContext, InputEvent, ScrollDelta,
        ScrollEvent, WindowBounds, WindowOptions, point, px, size,
    };
    use kubecove_gpui::{Inspector, assets::AppAssets, backend::Backend as _};
    use std::{
        path::{Path, PathBuf},
        sync::Arc,
    };

    fn capture(cx: &mut HeadlessAppContext, handle: AnyWindowHandle, out: &Path, view: &str) {
        cx.run_until_parked();
        // The web capture waits before its screenshot, so the map's fit transition
        // and every control transition have ended. This clock moves only when a
        // test advances it.
        cx.update_window(handle, |_, window, cx| {
            let root = gpui_kit::base::Root::read(window, cx).view().clone();
            if let Ok(inspector) = root.downcast::<Inspector>() {
                inspector.update(cx, |inspector, cx| inspector.finish_map_transition(cx));
            }
            kubecove_gpui::control_motion::Moving::finish(cx);
        })
        .unwrap();
        // The first frame measures the ownership map's viewport; the second fits the graph to it.
        // An overlay the view opened also starts its enter on the first frame, and the web
        // capture's wait covers that too.
        for _ in 0..2 {
            cx.update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                let root = gpui_kit::base::Root::read(window, cx).view().clone();
                if let Ok(inspector) = root.downcast::<Inspector>() {
                    inspector.update(cx, |inspector, cx| inspector.finish_overlay_motion(cx));
                }
            })
            .unwrap();
            cx.run_until_parked();
        }
        if view == "settings-updates.header-popover" {
            cx.update_window(handle, |_, window, _| {
                assert!(
                    window
                        .elements()
                        .iter()
                        .any(|element| element.label() == Some("Filter pods by owner.")),
                    "the update popover must show the release note before capture"
                );
            })
            .unwrap();
        }
        let image = cx
            .capture_screenshot(handle)
            .expect("offscreen rendering must be available");
        let path = out.join(format!("{view}.png"));
        image.save(&path).unwrap();
        println!(
            "gpui {view} {}x{} -> {}",
            image.width(),
            image.height(),
            path.display()
        );
    }

    fn act(
        cx: &mut HeadlessAppContext,
        handle: AnyWindowHandle,
        action: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::App),
    ) {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            action(window, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn open_launcher(cx: &mut HeadlessAppContext, handle: AnyWindowHandle) {
        act(cx, handle, |window, cx| {
            window.click("header-workspaces", cx)
        });
        act(cx, handle, |window, cx| {
            if window.try_find("exec-leave-confirm").is_some() {
                window.click("exec-leave-confirm", cx);
            }
        });
    }

    /// Keep the visible context when revealing a control, as browser automation does.
    fn reveal_detail(window: &mut gpui_kit::Window, id: &str, cx: &mut gpui_kit::App) {
        window.render_frame(cx);
        let viewport = window.find("detail-body").bounds();
        let target = window
            .find(gpui_kit::ElementId::Name(id.to_owned().into()))
            .bounds();
        let delta = if target.top() < viewport.top() {
            viewport.top() - target.top()
        } else if target.bottom() > viewport.bottom() {
            viewport.bottom() - target.bottom()
        } else {
            return;
        };
        scroll_detail(window, delta, cx);
    }

    fn scroll_detail(
        window: &mut gpui_kit::Window,
        delta: gpui_kit::Pixels,
        cx: &mut gpui_kit::App,
    ) {
        let position = window.find("detail-body").bounds().origin + point(px(4.), px(4.));
        window.pointer_move(position, None, cx);
        window.dispatch_event(
            ScrollEvent {
                position,
                delta: ScrollDelta::Pixels(point(px(0.), delta)),
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
    }

    pub fn run() {
        let (Some(fixture), Some(out)) = (
            std::env::var_os("KUBECOVE_VISUAL_FIXTURE"),
            std::env::var_os("KUBECOVE_VISUAL_OUT"),
        ) else {
            println!("visual: skipped; run `bun scripts/gpui-visual.ts`");
            return;
        };
        let out = PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        let views: Vec<String> = std::env::var("KUBECOVE_VISUAL_VIEWS")
            .unwrap_or_else(|_| "overview,resources,detail,yaml,cluster-overview".into())
            .split(',')
            .map(str::to_owned)
            .collect();
        for view in views {
            let mut fixture = Fixture::load(Path::new(&fixture));
            if view == "gateway" {
                fixture.add_gateway_api();
            }
            let backend = Arc::new(fixture);
            // The web capture sets this phase and reloads before it opens the launcher.
            if view == "launcher-errors" {
                *backend.shell_read_phase.lock().unwrap() = "contexts-failed".into();
            }
            // The startup check opens the offer automatically. Clicking the trigger would close it.
            if matches!(view.as_str(), "settings-account" | "settings-users") {
                backend.configure_account(if view == "settings-users" {
                    "admin"
                } else {
                    "member"
                });
            }
            if view == "settings-updates.header-popover" {
                backend.settings_script("update-available");
            }
            let mut cx = HeadlessAppContext::with_platform(
                gpui_kit::platform::current_platform(true).text_system(),
                Arc::new(AppAssets),
                gpui_kit::platform::current_headless_renderer,
            );
            cx.update(|cx| {
                gpui_kit::init(cx);
                kubecove_gpui::init(cx).expect("fonts load");
                // A view's steps open a sidebar branch and use its rows in one
                // window update, which the clock cannot move inside.
                kubecove_gpui::control_motion::Moving::set_instant_layout(true, cx);
            });
            if view == "design-system" {
                let handle = gallery::open(&mut cx);
                capture(&mut cx, handle, &out, &view);
                continue;
            }
            let window_backend = backend.clone();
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
                            Inspector::new(window_backend, window, cx).with_saved_workspace(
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
            match view.as_str() {
                "argo-connection" => {
                    act(&mut cx, handle, |w, cx| w.click("nav:GitOps", cx));
                    act(&mut cx, handle, |w, cx| {
                        assert!(parity_scroll::seek(
                            w,
                            cx,
                            "gitops-list",
                            "argo-connect-toolbar"
                        ));
                        w.click("argo-connect-toolbar", cx);
                    });
                }
                "argo-connected" | "argo-review" | "argo-desired" => {
                    act(&mut cx, handle, |w, cx| w.click("nav:GitOps", cx));
                    act(&mut cx, handle, |w, cx| {
                        assert!(parity_scroll::seek(
                            w,
                            cx,
                            "gitops-list",
                            "gitops-details:Application:argocd:tenant-ledger"
                        ));
                        w.click("gitops-details:Application:argocd:tenant-ledger", cx)
                    });
                    act(&mut cx, handle, |w, cx| {
                        parity_scroll::reveal(w, "detail-body", "argo-connect-open", cx);
                        w.click("argo-connect-open", cx);
                        w.render_frame(cx);
                        parity_scroll::reveal(w, "detail-body", "argo-external", cx);
                        w.click("argo-external", cx);
                        w.render_frame(cx);
                        parity_scroll::reveal(w, "detail-body", "argo-url", cx);
                        w.click("argo-url", cx);
                        w.input("https://argocd.example.test", cx);
                        parity_scroll::reveal(w, "detail-body", "argo-token", cx);
                        w.click("argo-token", cx);
                        w.input("parity-fixture-token", cx);
                    });
                    act(&mut cx, handle, |w, cx| {
                        parity_scroll::reveal(w, "detail-body", "argo-connect-submit", cx);
                        w.click("argo-connect-submit", cx);
                    });
                    if view == "argo-review" {
                        act(&mut cx, handle, |w, cx| {
                            reveal_detail(w, "argo-operation:Sync", cx);
                            w.click("argo-operation:Sync", cx);
                        });
                    }
                    if view == "argo-desired" {
                        act(&mut cx, handle, |w, cx| {
                            reveal_detail(w, "argo-view:Desired", cx);
                            w.click("argo-view:Desired", cx);
                        });
                    }
                    if view == "argo-connected" {
                        act(&mut cx, handle, |w, cx| {
                            reveal_detail(w, "argo-view:Changes", cx);
                            w.click("argo-view:Changes", cx);
                            w.render_frame(cx);
                            reveal_detail(w, "argo-diff:0", cx);
                        });
                    }
                }
                "settings-account"
                | "settings-users"
                | "settings-agents"
                | "settings-appearance"
                | "settings-sessions"
                | "settings-yaml"
                | "settings-diagnostics"
                | "settings-advanced"
                | "settings-remote"
                | "settings-updates"
                | "settings-kubeconfig" => {
                    act(&mut cx, handle, |window, cx| {
                        window.click("open-settings", cx)
                    });
                    let category = match view.as_str() {
                        "settings-account" | "settings-users" => "Account",
                        "settings-agents" => "AI agents",
                        "settings-appearance" => "Appearance",
                        "settings-sessions" => "Live sessions",
                        "settings-yaml" => "YAML",
                        "settings-diagnostics" => "Diagnostics",
                        "settings-advanced" => "Advanced",
                        "settings-remote" => "Remote server",
                        "settings-updates" => "Updates",
                        _ => "Kubeconfig",
                    };
                    act(&mut cx, handle, |window, cx| {
                        window.click(format!("settings-section:{category}"), cx)
                    });
                }
                "forward-start" | "forward-active" | "exec-session" => {
                    act(&mut cx, handle, |window, cx| {
                        window.click("open-resources", cx)
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click("search", cx);
                        window.input("payments-api-7d9c9b7f8d-k2r9p", cx);
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click(
                            "resource:Pod:payments:payments-api-7d9c9b7f8d-k2r9p:mock-dev",
                            cx,
                        )
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click(
                            if view == "exec-session" {
                                "show-exec"
                            } else {
                                "show-forward"
                            },
                            cx,
                        )
                    });
                    if view == "exec-session" {
                        act(&mut cx, handle, |window, cx| window.click("exec-start", cx));
                    } else {
                        act(&mut cx, handle, |window, cx| {
                            window.click("forward-remote", cx);
                            window.input("9090", cx);
                            window.click("forward-local", cx);
                            window.input("19090", cx);
                        });
                        if view == "forward-active" {
                            act(&mut cx, handle, |window, cx| {
                                window.click("forward-start", cx)
                            });
                        }
                    }
                }
                "overview" | "settings-updates.header-popover" => {}
                "live-limited" | "live-failed" | "live-reconnecting" => {
                    act(&mut cx, handle, |window, cx| {
                        window.click("open-resources", cx)
                    });
                    backend.replay_live(if view == "live-limited" {
                        "forbidden"
                    } else if view == "live-failed" {
                        "failed"
                    } else {
                        "reconnecting"
                    });
                    if view == "live-reconnecting" {
                        // The stale-data notice appears after STALE_NOTICE_DELAY.
                        cx.run_until_parked();
                        act(&mut cx, handle, |_, _| {});
                        cx.advance_clock(std::time::Duration::from_millis(1500));
                        act(&mut cx, handle, |window, _| {
                            assert_eq!(
                                window.find("live-notice").label(),
                                Some(
                                    "Showing last observed state. Activity indicators are paused until live updates recover."
                                )
                            );
                        });
                    }
                }
                "named-views" => {
                    act(&mut cx, handle, |window, cx| {
                        window.click("open-resources", cx)
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click("panel-control:Named views", cx)
                    });
                }
                "kind-picker" => {
                    act(&mut cx, handle, |window, cx| {
                        window.click("open-resources", cx)
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click("kinds-picker", cx)
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click("kind-search", cx);
                        window.input("Service", cx);
                    });
                }
                "resources-no-scope" => {
                    act(&mut cx, handle, |window, cx| {
                        window.click("open-resources", cx)
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click("kinds-picker", cx)
                    });
                    // Uncheck every selected kind, whatever the default scope holds.
                    loop {
                        let mut checked = None;
                        act(&mut cx, handle, |window, _| {
                            if window.try_find("kind-options").is_none() {
                                return;
                            }
                            checked = window
                                .within("kind-options")
                                .elements()
                                .into_iter()
                                .find(|element| element.description() == Some("checked"))
                                .map(|element| parity_locate::id(&element));
                        });
                        let Some(kind) = checked else { break };
                        act(&mut cx, handle, |window, cx| {
                            parity_locate::click_in(window, "kind-options", kind, cx)
                        });
                    }
                    act(&mut cx, handle, |window, cx| {
                        if window.try_find("kind-options").is_some() {
                            window.click("kinds-picker", cx);
                        }
                    });
                }
                "custom-search" => {
                    act(&mut cx, handle, |window, cx| {
                        window.click("nav-toggle:Custom Resources", cx)
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click("custom-resource-search", cx);
                        window.input("kustom", cx);
                    });
                }
                "gateway" => {
                    act(&mut cx, handle, |window, cx| {
                        window.click("nav-toggle:Custom Resources", cx)
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click("custom-group:gateway.networking.k8s.io", cx)
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click("custom-kind:gateway.networking.k8s.io/v1:HTTPRoute", cx)
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click("resource:HTTPRoute:payments:checkout:mock-dev", cx)
                    });
                    act(&mut cx, handle, |window, cx| {
                        parity_scroll::reveal(window, "detail-body", "gateway-card:2:1", cx);
                    });
                }
                "request-path" => {
                    act(&mut cx, handle, |window, cx| {
                        window.click("open-resources", cx)
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click("search", cx);
                        window.input("payments-api", cx);
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click("resource:Ingress:payments:payments-api:mock-dev", cx)
                    });
                    // The web capture scrolls the section to the top of the pane.
                    act(&mut cx, handle, |window, cx| {
                        let top = window.find("detail-body").bounds().top();
                        // The section's border and padding sit above its title.
                        let section = window.find("request-path-title").bounds().top() - px(16.);
                        scroll_detail(window, top - section, cx);
                    });
                }
                "custom-resources" => {
                    act(&mut cx, handle, |window, cx| {
                        window.click("nav-toggle:Custom Resources", cx)
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click("custom-group:kustomize.toolkit.fluxcd.io", cx)
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click(
                            "custom-kind:kustomize.toolkit.fluxcd.io/v1:Kustomization",
                            cx,
                        )
                    });
                }
                "usage-footer" => {
                    act(&mut cx, handle, |window, cx| {
                        window.click("open-settings", cx)
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click("setting:Show CPU and memory footer", cx)
                    });
                }
                "incidents" => act(&mut cx, handle, |window, cx| {
                    window.click("nav:Incidents", cx)
                }),
                "port-forwards" => act(&mut cx, handle, |window, cx| {
                    window.click("nav:Port Forwards", cx)
                }),
                "namespace-list" => {
                    act(&mut cx, handle, |window, cx| {
                        window.click("open-resources", cx)
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click("view-all-namespaces", cx)
                    });
                }
                "resources" | "metrics" => act(&mut cx, handle, |window, cx| {
                    window.click("open-resources", cx)
                }),
                "network-flow" => {
                    act(&mut cx, handle, |window, cx| {
                        window.click("open-resources", cx)
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click("map-mode:Network Flow", cx)
                    });
                }
                "logs.pod" | "logs.pod-paused" => {
                    act(&mut cx, handle, |window, cx| {
                        window.click("open-resources", cx)
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click("search", cx);
                        window.input("argocd-dex-server", cx);
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click(
                            "resource:Pod:argocd:argocd-dex-server-6d7f9c5b8-q4w2n:mock-dev",
                            cx,
                        )
                    });
                    act(&mut cx, handle, |window, cx| window.click("show-logs", cx));
                    if view == "logs.pod-paused" {
                        act(&mut cx, handle, |window, cx| window.click("log-pause", cx));
                    }
                }
                "detail"
                | "yaml"
                | "events"
                | "logs"
                | "revisions"
                | "actions"
                | "actions-image"
                | "actions-environment"
                | "actions-resources"
                | "actions-labels"
                | "actions-annotations"
                | "actions-rollback"
                | "yaml-edit"
                | "yaml-kyaml" => {
                    act(&mut cx, handle, |window, cx| {
                        window.click("open-resources", cx)
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click("search", cx);
                        window.input("payments-api", cx);
                    });
                    act(&mut cx, handle, |window, cx| {
                        window.click("resource:Deployment:payments:payments-api:mock-dev", cx)
                    });
                    if view != "detail" {
                        let tab = format!("show-{}", view.split('-').next().unwrap());
                        act(&mut cx, handle, |window, cx| window.click(tab, cx));
                    }
                    if let Some(editor) = view.strip_prefix("actions-") {
                        let label = match editor {
                            "image" => "Image",
                            "environment" => "Environment",
                            "resources" => "Requests and limits",
                            "labels" => "Labels",
                            "annotations" => "Annotations",
                            "rollback" => "Revision",
                            _ => unreachable!(),
                        };
                        act(&mut cx, handle, |window, cx| {
                            window.click("action-filter", cx);
                            window.input(label, cx);
                        });
                        let id = format!("action-{editor}");
                        act(&mut cx, handle, |window, cx| {
                            parity_scroll::reveal(window, "actions-scroll", &id, cx);
                            window.click(id, cx);
                        });
                        act(&mut cx, handle, |window, cx| {
                            parity_scroll::reveal(
                                window,
                                "actions-scroll",
                                &format!("action-row-{editor}"),
                                cx,
                            )
                        });
                    }
                    if view == "yaml-kyaml" {
                        act(&mut cx, handle, |window, cx| {
                            window.click("yaml-encoding", cx)
                        });
                        act(&mut cx, handle, |window, cx| {
                            window.press("down", cx);
                            window.press("enter", cx);
                        });
                    }
                    if view.starts_with("yaml-edit") {
                        act(&mut cx, handle, |window, cx| window.click("edit-draft", cx));
                    }
                }
                "cluster-overview" => act(&mut cx, handle, |window, cx| {
                    window.click("nav:Cluster Overview", cx)
                }),
                "rbac" => act(&mut cx, handle, |window, cx| window.click("nav:RBAC", cx)),
                "workspaces" => open_launcher(&mut cx, handle),
                "account-workspaces" => {
                    backend.configure_account("keepsWorkspaces");
                    drop(backend.connect_remote("http://127.0.0.1:43117".into(), "token".into()));
                    // Settings reads which server is selected.
                    for id in ["open-settings", "settings-back"] {
                        act(&mut cx, handle, |window, cx| window.click(id, cx));
                    }
                }
                "launcher-errors" => {
                    open_launcher(&mut cx, handle);
                    // The context read fails after its retries, which the parity runner
                    // also waits out before `expectLauncherRetry`.
                    for millis in [1000, 2000] {
                        cx.advance_clock(std::time::Duration::from_millis(millis));
                        cx.run_until_parked();
                    }
                }
                "workspace-editor" => {
                    open_launcher(&mut cx, handle);
                    act(&mut cx, handle, |window, cx| {
                        window.click(("workspace-edit", 1_usize), cx)
                    });
                }
                "settings" => act(&mut cx, handle, |window, cx| {
                    window.click("open-settings", cx)
                }),
                "palette" | "palette-preview" => {
                    act(&mut cx, handle, |window, cx| {
                        window.click("open-palette", cx)
                    });
                    act(&mut cx, handle, |window, cx| window.input("payments", cx));
                    if view == "palette-preview" {
                        act(&mut cx, handle, |window, cx| {
                            window.click("palette-preview-toggle", cx)
                        });
                    }
                }
                "gitops" | "gitops-list" | "flux" => {
                    act(&mut cx, handle, |window, cx| window.click("nav:GitOps", cx));
                    if view == "gitops-list" {
                        act(&mut cx, handle, |window, cx| {
                            window.click("gitops-view:List", cx)
                        });
                    }
                    if view == "flux" {
                        act(&mut cx, handle, |window, cx| {
                            window.click("nav-toggle:GitOps", cx)
                        });
                        act(&mut cx, handle, |window, cx| window.click("nav:Flux", cx));
                    }
                }
                "argo-app" | "yaml-edit-kyaml" => {
                    act(&mut cx, handle, |window, cx| window.click("nav:GitOps", cx));
                    act(&mut cx, handle, |window, cx| {
                        window.click("gitops-details:Application:argocd:root-application", cx)
                    });
                    if view == "yaml-edit-kyaml" {
                        act(&mut cx, handle, |window, cx| window.click("show-yaml", cx));
                        for picker in ["yaml-shape", "yaml-encoding"] {
                            act(&mut cx, handle, |window, cx| window.click(picker, cx));
                            act(&mut cx, handle, |window, cx| {
                                window.press("down", cx);
                                window.press("enter", cx);
                            });
                        }
                        act(&mut cx, handle, |window, cx| window.click("edit-draft", cx));
                    }
                }
                "argo-workspace" => {
                    act(&mut cx, handle, |window, cx| window.click("nav:GitOps", cx));
                    act(&mut cx, handle, |window, cx| {
                        window.click(
                            "gitops-resources:argoApp:mock-dev:argocd:platform-argocd",
                            cx,
                        )
                    });
                }
                "helm" | "helm-list" | "helm-release" => {
                    act(&mut cx, handle, |window, cx| window.click("nav:Helm", cx));
                    if view == "helm-list" {
                        act(&mut cx, handle, |window, cx| {
                            window.click("helm-view:List", cx)
                        });
                    }
                    if view == "helm-release" {
                        act(&mut cx, handle, |window, cx| {
                            window.click("helm-details:platform:metrics-gateway", cx)
                        });
                        act(&mut cx, handle, |window, cx| {
                            assert!(parity_scroll::seek(
                                window,
                                cx,
                                "helm-list",
                                "helm-release-details"
                            ));
                            let list = window.find("helm-list").bounds();
                            let details = window.find("helm-release-details").bounds();
                            let position = list.origin + point(px(4.), px(4.));
                            window.pointer_move(position, None, cx);
                            window.dispatch_event(
                                ScrollEvent {
                                    position,
                                    delta: ScrollDelta::Pixels(point(
                                        px(0.),
                                        list.origin.y - details.origin.y,
                                    )),
                                    ..Default::default()
                                }
                                .to_platform_input(),
                                cx,
                            );
                        });
                    }
                }
                other => panic!("unknown view: {other}"),
            }
            if view == "metrics" {
                act(&mut cx, handle, |window, cx| {
                    window.click("search", cx);
                    window.input("payments-api", cx);
                });
            }
            capture(&mut cx, handle, &out, &view);
        }
    }
}
