//! Fleet comparison, API compatibility and certificate expiry (ADR 0055), exported from
//! `tauri-dev-mock-fleet.ts` by mock state.
use super::super::*;
use kubecove_lib::models::{FleetApiReport, FleetContextReport};

#[derive(Default, Deserialize)]
pub struct FleetFixture {
    #[serde(default)]
    states: HashMap<String, Vec<ContextAnswers>>,
    /// Empty means `base`.
    #[serde(skip)]
    state: Mutex<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ContextAnswers {
    context: String,
    report: Result<FleetContextReport, AppError>,
    report_with_tls: Result<FleetContextReport, AppError>,
    /// By the asked target version. The empty key asks for none.
    apis: HashMap<String, Result<FleetApiReport, AppError>>,
}

// The visual and frame harnesses share the fixture but run no scenarios.
#[allow(dead_code)]
impl FleetFixture {
    /// `configureFleet` of the web mock.
    pub fn configure(&self, state: &str) {
        assert!(self.states.contains_key(state), "No fleet state {state}");
        state.clone_into(&mut self.state.lock().unwrap());
    }

    fn answers(&self, context: &str) -> Result<&ContextAnswers, AppError> {
        let state = self.state.lock().unwrap();
        let state = if state.is_empty() {
            "base"
        } else {
            state.as_str()
        };
        self.states
            .get(state)
            .and_then(|contexts| contexts.iter().find(|entry| entry.context == context))
            .ok_or_else(|| {
                AppError::new(
                    format!("No fixture fleet report of {context}"),
                    AppErrorKind::NotFound,
                )
            })
    }

    pub fn report(&self, context: &str, tls: bool) -> Result<FleetContextReport, AppError> {
        let answers = self.answers(context)?;
        if tls {
            answers.report_with_tls.clone()
        } else {
            answers.report.clone()
        }
    }

    pub fn apis(&self, context: &str, target: &str) -> Result<FleetApiReport, AppError> {
        self.answers(context)?
            .apis
            .get(target)
            .cloned()
            .unwrap_or_else(|| {
                Err(AppError::new(
                    format!("No fixture API report of {context} for {target}"),
                    AppErrorKind::NotFound,
                ))
            })
    }
}

// Reads pass the timing gate, so `mockTiming` can hold one context.
macro_rules! fixture {
    () => {
        fn fleet_context(
            &self,
            context: String,
            _namespaces: Vec<String>,
            include_tls_secrets: bool,
        ) -> Read<kubecove_lib::models::FleetContextReport> {
            let gate = self.timing.read("get_fleet_context", &context, "", ());
            let report = self.areas.fleet.report(&context, include_tls_secrets);
            Box::pin(async move {
                gate.await?;
                report
            })
        }
        fn fleet_api_compatibility(
            &self,
            context: String,
            _namespaces: Vec<String>,
            target_version: Option<String>,
        ) -> Read<kubecove_lib::models::FleetApiReport> {
            let gate = self
                .timing
                .read("get_fleet_api_compatibility", &context, "", ());
            let target = target_version.unwrap_or_default();
            let report = self.areas.fleet.apis(&context, &target);
            Box::pin(async move {
                gate.await?;
                report
            })
        }
    };
}
pub(crate) use fixture;
