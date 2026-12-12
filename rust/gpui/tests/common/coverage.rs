use super::*;
use serde::de::DeserializeOwned;

#[derive(Default)]
pub(super) struct CoverageState {
    script: Mutex<String>,
    pub(super) log_download: Mutex<Option<String>>,
    pending: Mutex<Vec<tokio::sync::oneshot::Sender<String>>>,
    pub(super) unexpected: super::unexpected::Unexpected,
}

impl Fixture {
    // Other fixture harnesses do not inject a subsequent log message.
    #[allow(dead_code)]
    pub fn emit_coverage_log(&self) {
        self.detail_tabs.emit_log();
    }
    #[allow(dead_code)]
    pub fn take_log_download(&self) -> Option<String> {
        self.coverage_state.log_download.lock().unwrap().take()
    }
    pub(super) fn coverage_script(&self) -> String {
        self.coverage_state.script.lock().unwrap().clone()
    }
    // The native and visual harnesses share the fixture but do not drive coverage scripts.
    #[allow(dead_code)]
    pub fn configure_coverage(&self, script: &str) {
        *self.coverage_state.script.lock().unwrap() = script.into();
        for sender in self.coverage_state.pending.lock().unwrap().drain(..) {
            let _ = sender.send(script.into());
        }
    }

    /// `coverageStopForward`: "stop-failed" refuses forward stops, and a stop for a
    /// forward the fixture does not run is an unexpected request.
    pub(super) fn coverage_stop_forward(&self, id: String) -> Read<bool> {
        let state = self.coverage_state.clone();
        let known = self
            .session_controls
            .list(&self.live_sessions.port_forwards)
            .iter()
            .any(|session| session.id == id);
        let stop = self.session_controls.stop(id.clone());
        self.timing.wrap(
            "stop_port_forward",
            "",
            Box::pin(async move {
                if *state.script.lock().unwrap() == "stop-failed" {
                    let message = if known {
                        "Controlled stop failure".to_owned()
                    } else {
                        state.unexpected.record("forward stop", &id)
                    };
                    return Err(AppError::new(message, AppErrorKind::Cluster));
                }
                stop.await
            }),
        )
    }

    pub(super) fn coverage_start_exec<T: Send + 'static>(&self, base: Read<T>) -> Read<T> {
        if self.coverage_script() != "start-pending-empty" {
            return base;
        }
        let (sender, receiver) = tokio::sync::oneshot::channel();
        self.coverage_state.pending.lock().unwrap().push(sender);
        Box::pin(async move {
            let _ = receiver.await;
            base.await
        })
    }

    /// `coverageStopExec`: "stop-failed" refuses exec stops and "stop-pending" holds
    /// them until the next script.
    pub(super) fn coverage_stop_exec(&self, base: Read<bool>) -> Read<bool> {
        match self.coverage_script().as_str() {
            "stop-failed" => Box::pin(async {
                Err(AppError::new(
                    "Controlled stop failure",
                    AppErrorKind::Cluster,
                ))
            }),
            "stop-pending" | "stop-pending-empty" => {
                let (sender, receiver) = tokio::sync::oneshot::channel();
                self.coverage_state.pending.lock().unwrap().push(sender);
                Box::pin(async move {
                    let _ = receiver.await;
                    base.await
                })
            }
            _ => base,
        }
    }

    pub(super) fn coverage_read<T: DeserializeOwned + Send + 'static>(
        &self,
        command: &str,
        base: Read<T>,
    ) -> Read<T> {
        self.coverage_state.read(command, base, |script| {
            self.coverage
                .get(script)
                .and_then(|entries| entries.get(command))
        })
    }

    /// A selective inventory may never poll this read. Only register loading
    /// gates when it does, using the script active at that point.
    pub(super) fn deferred_coverage_read<T: DeserializeOwned + Send + 'static>(
        &self,
        command: &'static str,
        base: Read<T>,
    ) -> Read<T> {
        let state = self.coverage_state.clone();
        let entries: HashMap<_, _> = self
            .coverage
            .iter()
            .filter_map(|(script, responses)| {
                Some((script.clone(), responses.get(command)?.clone()))
            })
            .collect();
        Box::pin(async move {
            state
                .read(command, base, |script| entries.get(script))
                .await
        })
    }
}

impl CoverageState {
    fn read<'a, T: DeserializeOwned + Send + 'static>(
        &self,
        command: &str,
        base: Read<T>,
        entry: impl FnOnce(&str) -> Option<&'a serde_json::Value>,
    ) -> Read<T> {
        let script = self.script.lock().unwrap().clone();
        if script == "startup-failed" && command == "get_kubeconfig_sources" {
            return Box::pin(async {
                Err(AppError::new(
                    "Controlled source read failure",
                    AppErrorKind::Cluster,
                ))
            });
        }
        if (script == "loading" && command != "get_kubeconfig_sources")
            || (script == "detail-loading" && command == "get_helm_release_details")
            || (script == "enrichment-loading"
                && matches!(command, "get_resource_details" | "list_resource_topology"))
        {
            let (sender, receiver) = tokio::sync::oneshot::channel();
            self.pending.lock().unwrap().push(sender);
            return Box::pin(async move {
                if receiver.await.ok().as_deref() == Some("failed") {
                    return Err(AppError::new(
                        "Controlled inspection failure",
                        AppErrorKind::Cluster,
                    ));
                }
                base.await
            });
        }
        let Some(entry) = entry(&script) else {
            return base;
        };
        let error = entry
            .get("error")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let result = entry.get("result").cloned();
        Box::pin(async move {
            if let Some(error) = error {
                return Err(AppError::new(error, AppErrorKind::Cluster));
            }
            if let Some(result) = result {
                return Ok(serde_json::from_value(result).expect("exported coverage response"));
            }
            base.await
        })
    }
}
