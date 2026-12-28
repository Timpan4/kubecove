//! Runs one shared scenario: a fresh fixture and window, the startup steps
//! that apply before the client starts, the fixture controls and clock
//! advances a step needs, then the step's action through `act` and `finish`.

use super::*;

/// Runs a step's checks in the window and re-raises their panic only after the update ends.
/// A panic that unwinds through `update_window` skips GPUI's end-of-update bookkeeping, so
/// effects stop flushing for the rest of the process and later scenarios fail on missing
/// elements.
pub(super) fn check_in_window(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    check: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::App),
) {
    let outcome = cx
        .update_window(handle, |_, window, cx| {
            std::panic::catch_unwind(AssertUnwindSafe(|| check(window, cx)))
        })
        .unwrap();
    if let Err(payload) = outcome {
        std::panic::resume_unwind(payload);
    }
}

/// The panic text, plus the last step the driver reached.
pub(super) fn failure_message(artifacts: &OsString, payload: Box<dyn Any + Send>) -> String {
    let panic = payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| {
            payload
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
        })
        .unwrap_or_else(|| "panic without a message".to_owned());
    // The step loop writes the shard-specific name, so read the same one.
    let last_step =
        fs::read_to_string(Path::new(artifacts).join(artifact_name("gpui-progress", "txt")))
            .unwrap_or_default();
    format!("{panic} (last step: {})", last_step.trim())
}

pub(super) fn run_scenario(
    cx: &mut TestAppContext,
    scenario: &Value,
    artifacts: &OsString,
    fixture: &OsString,
    window: &mut Option<AnyWindowHandle>,
    after_step: &mut dyn FnMut(&mut TestAppContext, AnyWindowHandle, usize),
) {
    let id = string(scenario, "id");
    // Scenarios share one app. `setReducedMotion` must not outlive its scenario,
    // as the web driver's media emulation ends with its page.
    cx.update(|cx| cx.set_reduce_motion(false));
    // Steps open a sidebar branch and use its rows in one window update, where the clock cannot
    // move, so branches open at once. `motion:branch` in `control_motion.rs` follows the fold.
    cx.update(|cx| kubecove_gpui::control_motion::Moving::set_instant_layout(true, cx));
    // A fresh fixture per scenario, as the web driver reloads the page and its
    // in-memory mock state.
    let mut fixture = Fixture::load(Path::new(fixture));
    let steps = scenario["steps"].as_array().unwrap();
    if steps.iter().any(|step| step["phase"] == "gateway-api") {
        fixture.add_gateway_api();
    }
    let backend = Arc::new(fixture);
    // A scenario that starts without a workspace leaves the launcher as the startup view.
    let seeded = steps
        .first()
        .is_none_or(|step| step["action"] != "startWithoutWorkspace");
    // Leading phase and hold steps apply before the client starts, as the
    // web driver's first load does for shell reads.
    let startup_steps = steps
        .iter()
        .take_while(|step| {
            step["action"] == "configureShellRead"
                || (step["action"] == "mockTiming" && step["control"]["operation"] == "hold")
        })
        .count();
    for step in &steps[..startup_steps] {
        if step["action"] == "configureShellRead" {
            *backend.shell_read_phase.lock().unwrap() = string(step, "phase").to_owned();
        } else {
            backend.timing_control(&step["control"]);
        }
    }
    let initial_coverage = scenario["steps"]
        .as_array()
        .unwrap()
        .first()
        .filter(|step| {
            step["action"] == "coverageScript"
                && matches!(string(step, "script"), "loading" | "startup-failed")
        });
    if let Some(step) = initial_coverage {
        backend.configure_coverage(string(step, "script"));
    }
    let window_backend = backend.clone();
    let opening = cx.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                // The web driver's viewport.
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
                    let inspector = Inspector::new(window_backend, window, cx);
                    if seeded {
                        inspector.with_saved_workspace("Parity mock workspace", "mock-dev", cx)
                    } else {
                        inspector
                    }
                })
            },
        )
    });
    cx.run_until_parked();
    let (opened, _) = futures::FutureExt::now_or_never(opening)
        .expect("window opened")
        .unwrap();
    // Recorded so a failing scenario can close its window before the next one opens.
    *window = Some(opened);
    let mut handle = opened;
    // After `controlClock` the scenario owns the clock, as the web driver's paused page clock does.
    let mut scenario_clock = false;
    // After `holdOverlayMotion` overlay runs move only with `advanceOverlayMotion`. A paused web
    // clock does not hold them, because CSS animations do not read it.
    let mut held_overlays = false;
    for (index, step) in scenario["steps"].as_array().unwrap().iter().enumerate() {
        if index < startup_steps {
            continue;
        }
        scenario_clock |= step["action"] == "controlClock";
        held_overlays |= step["action"] == "holdOverlayMotion";
        if (step["action"] == "expectArgoText"
            && matches!(
                step["text"].as_str(),
                Some("Fixture discovery unavailable" | "Fixture provider detection unavailable")
            ))
            || (step["action"] == "expectPageText"
                && matches!(
                    step["text"].as_str(),
                    Some("Scripted page refresh failure" | "Failed to load resources")
                ))
            || (step["action"] == "expectLiveState" && step["label"] == "Refresh failed")
            || (step["action"] == "coverageText"
                && matches!(
                    step["text"].as_str(),
                    Some(
                        "Helm details unavailable"
                            | "Helm releases unavailable"
                            | "Incidents unavailable"
                            | "Kubeconfig sources failed"
                            | "Live sessions unavailable"
                            | "RBAC inspection unavailable"
                            | "Failed to load ownership map"
                    )
                ))
            || step["action"] == "expectLauncherRetry"
            || step["action"] == "expectFriendlyError"
            || step["action"] == "expectOverviewRetry"
            || step["action"] == "expectOverviewHealth"
            || step["action"] == "expectWorkspaceReadWarning"
            || step["action"] == "expectResourceReadWarning"
        {
            for millis in [1000, 2000] {
                cx.background_executor
                    .advance_clock(std::time::Duration::from_millis(millis));
                cx.run_until_parked();
            }
        }
        if step["action"] == "mockTiming" {
            // A cancelled kind discovery read retries after the first retry delay.
            if step["control"]["operation"] == "expectRequests"
                || (step["control"]["operation"] == "expectNoError"
                    && step["control"]["command"] == "list_resource_kinds")
            {
                cx.background_executor
                    .advance_clock(std::time::Duration::from_millis(1000));
                cx.run_until_parked();
            }
            if step["control"]["operation"] == "expectNoRetry" {
                // The web's default maximum retry delay in query-core/src/retryer.ts.
                cx.background_executor
                    .advance_clock(std::time::Duration::from_millis(
                        if step["control"]["command"] == "get_backend_diagnostics" {
                            1000
                        } else {
                            30_000
                        },
                    ));
                cx.run_until_parked();
            }
            if step["control"]["operation"] == "expectNoError" {
                check_in_window(cx, handle, |window, cx| {
                    window.render_frame(cx);
                    for id in [
                        "surface-error",
                        "load-error",
                        "gitops-error",
                        "argo-discovery-error",
                    ] {
                        assert!(
                            window.try_find(id).is_none(),
                            "Read error shown while retry is pending"
                        );
                    }
                });
            }
            backend.timing_control(&step["control"]);
            if step["control"]["operation"] == "contend" {
                for read in backend.competing_reads(&step["control"]) {
                    cx.background_executor
                        .spawn(async move {
                            let _ = read.await;
                        })
                        .detach();
                }
            }
            cx.run_until_parked();
            if !scenario_clock
                && step["control"]["operation"] == "release"
                && step["control"]["command"] == "list_resource_topology"
            {
                // read_retry.rs uses TanStack's first cancelled-read backoff.
                cx.background_executor
                    .advance_clock(std::time::Duration::from_millis(1000));
                cx.run_until_parked();
            }
            if step["control"]["operation"] == "release"
                && step["control"]["command"] == "start_resource_watch"
            {
                // live-view-refresh.ts coalesces changes for 250 ms.
                cx.background_executor
                    .advance_clock(std::time::Duration::from_millis(250));
                cx.run_until_parked();
            }
        }
        if step["action"] == "configureArgoInventory" {
            *backend.argo.inventory_mode.lock().unwrap() = string(step, "mode").into();
        }
        if step["action"] == "refreshDeliveries" {
            *backend.delivery_list_mode.lock().unwrap() = string(step, "mode").into();
        }
        if step["action"] == "configureGitOpsControllers" {
            *backend.gitops_controller_mode.lock().unwrap() = string(step, "mode").into();
        }
        flux_operations::prepare(&backend, step);
        areas::prepare(&backend, step);
        if !scenario_clock && areas::follows_run(step) {
            // A Plan run has at most ten frames, and the client reads one a second.
            for _ in 0..10 {
                cx.background_executor
                    .advance_clock(std::time::Duration::from_millis(1000));
                cx.run_until_parked();
            }
        }
        if step["action"] == "ageArgoProfileId" {
            argo::age_profile_id(&backend, string(step, "url"));
        }
        if step["action"] == "configureArgoRecovery" {
            backend.argo_recovery.configure(string(step, "state"));
        }
        if step["action"] == "expectArgoSubmissions" {
            assert_eq!(backend.argo_recovery.submissions(), number(step, "count"));
        }
        if step["action"] == "configureArgoMock" {
            backend.argo.configure(string(step, "script"));
            if step["script"] == "snapshot-error" {
                cx.background_executor
                    .advance_clock(std::time::Duration::from_millis(15_000));
                cx.run_until_parked();
            }
        }
        if step["action"] == "configureShellRead" {
            *backend.shell_read_phase.lock().unwrap() = string(step, "phase").to_owned();
        }
        if step["action"] == "configureMcpSettingsFile" {
            backend.configure_mcp_settings_file(string(step, "file"));
        }
        if step["action"] == "coverageScript" && (index != 0 || initial_coverage.is_none()) {
            backend.configure_coverage(string(step, "script"));
        }
        if step["action"] == "coverageCheck" && step["check"] == "emit-log" {
            backend.emit_coverage_log();
        }
        if step["action"] == "logPodsEvent" {
            backend.log_pods_event(string(step, "event"));
            cx.run_until_parked();
        }
        if step["action"] == "expectLogPodStreams" {
            assert_eq!(
                backend.open_log_pod_streams() as u64,
                number(step, "count"),
                "open Pod log streams"
            );
        }
        if step["action"] == "failWorkspaceContext" {
            *backend.failed_workspace_context.lock().unwrap() =
                Some(string(step, "context").to_owned());
        }
        if step["action"] == "holdWorkspaceContext" {
            let mut held = backend.held_workspace_context.lock().unwrap();
            assert!(held.is_none(), "a context is already held");
            *held = Some((
                string(step, "context").to_owned(),
                tokio::sync::watch::channel(false).0,
            ));
        }
        if step["action"] == "releaseWorkspaceContext" {
            let (context, release) = backend
                .held_workspace_context
                .lock()
                .unwrap()
                .take()
                .expect("no context is held");
            assert_eq!(
                context,
                string(step, "context"),
                "released a context not held"
            );
            release.send_replace(true);
            cx.run_until_parked();
        }
        if step["action"] == "expectMcpRequests" {
            assert_eq!(backend.mcp_requests(), strings(step, "requests"));
        }
        if step["action"] == "expectMcpCopy" {
            use kubecove_gpui::backend::Backend;
            let preferences = serde_json::to_string(&backend.load_preferences().unwrap()).unwrap();
            assert!(
                !preferences.contains("parity-mcp"),
                "MCP credentials must not enter preferences"
            );
        }
        if step["action"] == "expectDocumentationRequest" {
            assert_eq!(backend.documentation_requests(), vec![string(step, "url")]);
        }
        if step["action"] == "restartClient"
            || (step["action"] == "configureShellRead" && step["phase"] != "ready")
        {
            cx.update_window(handle, |_, window, _| window.remove_window())
                .unwrap();
            let window_backend = backend.clone();
            let opening = cx.update(|cx| {
                gpui_kit::open_window(
                    WindowOptions {
                        // The web driver's viewport.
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
            let (reopened, _) = futures::FutureExt::now_or_never(opening)
                .expect("window opened")
                .unwrap();

            handle = reopened;
            *window = Some(reopened);
        }
        if step["action"] == "reopenStoredSettings" {
            backend.reopen_settings_storage();
        }
        if step["action"] == "configureSettingsMock" {
            backend.settings_script(string(step, "script"));
        }
        if step["action"] == "configureAccountMock" {
            backend.configure_account(string(step, "script"));
        }
        if step["action"] == "dropRemoteConnection" {
            backend.drop_remote_connection();
        }
        if step["action"] == "remoteSessionSignal" {
            backend.remote_signal(serde_json::from_value(step["state"].clone()).unwrap());
        }
        if step["action"] == "expectRuntimeEndpoint" {
            assert_eq!(backend.runtime_endpoint(), string(step, "value"));
        }
        if step["action"] == "expectWorkspaceExport" {
            backend.expect_workspace_export(string(step, "name"));
        }
        if step["action"] == "expectExportedShortcut" {
            backend.expect_exported_shortcut(string(step, "name"), &step["shortcut"]);
        }
        if step["action"] == "replayLiveData" {
            backend.replay_live(string(step, "script"));
        }
        if step["action"] == "expectWatchStart" {
            backend.expect_watch_start(string(step, "kind"), step["resourceVersion"].as_str());
        }
        if step["action"] == "replayPageReads" {
            backend.replay_page_reads(string(step, "phase"));
            cx.run_until_parked();
            cx.background_executor
                .advance_clock(std::time::Duration::from_millis(250));
            cx.run_until_parked();
        }
        if step["action"] == "focusStalePage" {
            gpui_kit::VisualTestContext::from_window(handle, cx).deactivate_window();
            cx.background_executor
                .advance_clock(std::time::Duration::from_millis(
                    if step["page"] == "RBAC" {
                        30_000
                    } else {
                        15_000
                    },
                ));
            cx.update_window(handle, |_, window, _| window.activate_window())
                .unwrap();
            cx.run_until_parked();
        }
        if step["action"] == "setWindowActive" {
            if step["active"] == true {
                cx.update_window(handle, |_, window, _| window.activate_window())
                    .unwrap();
            } else {
                gpui_kit::VisualTestContext::from_window(handle, cx).deactivate_window();
            }
            cx.run_until_parked();
        }
        if step["action"] == "completeArgoOperation" {
            backend.complete_argo_operation();
            cx.background_executor
                .advance_clock(std::time::Duration::from_millis(15_000));
            cx.run_until_parked();
        }
        if step["action"] == "replaySessions" {
            backend.replay_sessions(string(step, "script"));
            // The live-session query interval in `portForwardLifecycle.ts`.
            cx.background_executor
                .advance_clock(std::time::Duration::from_millis(3_000));
            cx.run_until_parked();
        }
        if step["action"] == "terminalOutput" {
            backend.terminal_output(string(step, "container"), string(step, "data"));
            cx.run_until_parked();
        }
        let mut events_offset = None;
        if step["action"] == "resizeViewport" && step["preserveEventScroll"] == true {
            check_in_window(cx, handle, |window, _| {
                let offset = detail_scroll::event_offset(window);
                assert!(offset > px(0.), "Events must be scrolled before resize");
                events_offset = Some(offset);
            });
        }
        if step["action"] == "resizeViewport" {
            cx.simulate_window_resize(
                handle,
                size(
                    px(number(step, "width") as f32),
                    px(number(step, "height") as f32),
                ),
            );
            cx.run_until_parked();
        }
        if step["action"] == "terminalFit" {
            cx.simulate_window_resize(
                handle,
                size(
                    px(number(step, "width") as f32),
                    px(number(step, "height") as f32),
                ),
            );
            cx.run_until_parked();
        }
        println!("parity {id} step {index}: {}", string(step, "action"));
        fs::write(
            Path::new(&artifacts).join(artifact_name("gpui-progress", "txt")),
            format!("{id} step {index}: {}\n", string(step, "action")),
        )
        .unwrap();
        // Reads a render starts must settle before the step observes or acts.
        cx.update_window(handle, |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
        if let Some(before) = events_offset {
            check_in_window(cx, handle, |window, _| {
                assert_eq!(detail_scroll::event_offset(window), before);
            });
        }
        if !held_overlays {
            check_in_window(cx, handle, overlay_motion::settle);
        }
        if matches!(
            string(step, "action"),
            "advanceClock" | "advanceOverlayMotion"
        ) {
            // The tracker's tick updates the window, so advance outside the window update below.
            cx.background_executor
                .advance_clock(std::time::Duration::from_millis(number(step, "ms")));
            cx.run_until_parked();
        }
        if step["action"] == "terminalRelease" {
            terminal::advance_drag_scroll(cx, number(step, "ms"));
        }
        if !scenario_clock && step["action"] == "expectLiveState" && step["notice"].is_string() {
            // Match the web driver's wait for the notice to appear.
            cx.background_executor
                .advance_clock(std::time::Duration::from_millis(1500));
            cx.run_until_parked();
        } else if !scenario_clock
            && matches!(
                string(step, "action"),
                "expectLiveState" | "expectContextsLoading"
            )
        {
            // Give a recovered notice its minimum visible time, or let the context loader appear.
            let delay = if step["action"] == "expectLiveState" {
                1000
            } else {
                300
            };
            cx.background_executor
                .advance_clock(std::time::Duration::from_millis(delay));
            cx.run_until_parked();
        }
        if step["action"] == "replayLiveData" && !scenario_clock {
            // Advance the production web refresh throttle, not wall-clock sleeps.
            cx.background_executor
                .advance_clock(std::time::Duration::from_millis(250));
            cx.run_until_parked();
        }
        if step["action"] == "configurePreset" {
            live_sessions::fill_preset(cx, handle, step);
        }
        check_in_window(cx, handle, |window, cx| {
            window.render_frame(cx);
            act(window, cx, step);
        });
        cx.run_until_parked();
        check_in_window(cx, handle, |window, cx| {
            window.render_frame(cx);
            if !held_overlays {
                overlay_motion::settle(window, cx);
            }
            finish(window, cx, step);
        });
        cx.run_until_parked();
        if step["action"] == "expectLogDownload" {
            assert_eq!(
                backend.take_log_download().as_deref(),
                Some(string(step, "text"))
            );
        }
        if matches!(string(step, "action"), "editYaml" | "replaceYamlDraft") {
            // The editor lints a changed draft after its 450 ms delay.
            cx.background_executor
                .advance_clock(std::time::Duration::from_millis(450));
            cx.run_until_parked();
        }
        if step["action"] == "openResources"
            && backend.failed_workspace_context.lock().unwrap().is_some()
        {
            // The failed context's read retries after read_retry.rs's delays before the page settles.
            for millis in [1000, 2000] {
                cx.background_executor
                    .advance_clock(std::time::Duration::from_millis(millis));
                cx.run_until_parked();
            }
        }
        after_step(cx, handle, index);
    }
    let unexpected = backend.unexpected_requests();
    assert!(unexpected.is_empty(), "{}", unexpected.join("\n"));
    cx.update_window(handle, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}
