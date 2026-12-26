//! Reviewed Helm release operations and chart sources (ADR 0050), exported from
//! `tauri-dev-mock-helm-operations.ts` with that mock's own script.
use super::super::*;
use kubecove_lib::models::{
    HelmChartDetails, HelmChartFetchRequest, HelmChartFile, HelmChartSearchRequest,
    HelmChartSearchResult, HelmChartSource, HelmChartSourceApproval, HelmChartSourceKind,
    HelmChartSourceRequest, HelmChartVersion, HelmChartVersionsRequest, HelmOperationConfirmation,
    HelmOperationIntent, HelmOperationPreview, HelmOperationRequest, HelmOperationRun,
    HelmOperationRunRequest, HelmOperationState, HelmOperationStateRequest, PlanRunState,
};

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct HelmOperationsFixture {
    sources: Vec<HelmChartSource>,
    charts: Vec<HelmChartDetails>,
    versions: Vec<HelmChartVersion>,
    search: Option<HelmChartSearchResult>,
    states: Vec<ScriptedState>,
    reviews: Vec<Review>,
    #[serde(skip)]
    script: Mutex<Script>,
}

#[derive(Deserialize)]
struct ScriptedState {
    condition: String,
    state: HelmOperationState,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Review {
    /// Set when only this state of the release has the review.
    condition: Option<String>,
    chart_digest: Option<String>,
    to_revision: Option<i32>,
    preview: HelmOperationPreview,
    /// The same review with values that the schema refuses.
    invalid: Option<HelmOperationPreview>,
    /// Absent when the review is blocked.
    runs: Option<Runs>,
    changed: Option<AppError>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Runs {
    running: HelmOperationRun,
    completed: HelmOperationRun,
    stopped: HelmOperationRun,
    hook_fails: HelmOperationRun,
    lost_answer: HelmOperationRun,
}

#[derive(Default)]
struct Script {
    condition: Option<String>,
    schema_invalid: bool,
    changed: bool,
    next_run: Option<String>,
    sources: Vec<HelmChartSource>,
    held: Vec<HelmChartDetails>,
    /// The review ID and its position in `reviews`.
    pending: Option<(String, usize)>,
    /// Newest first, each with its position in `reviews`.
    runs: Vec<(HelmOperationRun, usize)>,
    submissions: u64,
    sequence: u64,
}

fn answer<T: Send + 'static>(result: Result<T, AppError>) -> Read<T> {
    Box::pin(async move { result })
}

fn missing(what: &str) -> AppError {
    AppError::new(
        format!("No exported Helm operation: {what}"),
        AppErrorKind::NotFound,
    )
}

fn invalid(message: &str) -> AppError {
    AppError::new(message, AppErrorKind::Validation)
}

// The visual and frame harnesses share the fixture but run no scenarios.
#[allow(dead_code)]
impl HelmOperationsFixture {
    /// `configureHelmOperations` of the web mock.
    pub fn configure(&self, state: &str) {
        let mut script = self.script.lock().unwrap();
        match state {
            "base" | "pending" | "abandoned" | "denied" | "engine-missing" => {
                *script = Script {
                    condition: Some(state.to_owned()),
                    sequence: script.sequence,
                    ..Default::default()
                }
            }
            "schema-invalid" => script.schema_invalid = true,
            "changed-after-review" => script.changed = true,
            "run-holds" | "hook-fails" | "lost-answer" => script.next_run = Some(state.to_owned()),
            "run-finishes" => {
                for (run, review) in &mut script.runs {
                    if run.state == PlanRunState::Running
                        && let Some(runs) = &self.reviews[*review].runs
                    {
                        *run = named(&runs.completed, &run.run_id);
                    }
                }
            }
            other => panic!("unknown Helm operation state {other}"),
        }
    }

    pub fn unfinished(&self) -> bool {
        matches!(
            self.script.lock().unwrap().condition.as_deref(),
            Some("pending" | "abandoned")
        )
    }

    pub fn submissions(&self) -> u64 {
        self.script.lock().unwrap().submissions
    }
}

fn named(run: &HelmOperationRun, run_id: &str) -> HelmOperationRun {
    HelmOperationRun {
        run_id: run_id.to_owned(),
        ..run.clone()
    }
}

impl HelmOperationsFixture {
    pub fn state(&self, request: &HelmOperationStateRequest) -> Read<HelmOperationState> {
        let script = self.script.lock().unwrap();
        let condition = script.condition.as_deref().unwrap_or("base");
        answer(
            self.states
                .iter()
                .find(|entry| entry.condition == condition && entry.state.target == request.target)
                .map(|entry| entry.state.clone())
                .ok_or_else(|| missing(&format!("state of {}", request.target.name))),
        )
    }

    pub fn preview(&self, request: &HelmOperationRequest) -> Read<HelmOperationPreview> {
        let mut script = self.script.lock().unwrap();
        script.pending = None;
        let (digest, revision) = match &request.intent {
            HelmOperationIntent::Install { chart_digest, .. }
            | HelmOperationIntent::Upgrade { chart_digest, .. } => (Some(chart_digest), None),
            HelmOperationIntent::Rollback { to_revision, .. } => (None, Some(*to_revision)),
            HelmOperationIntent::Uninstall { .. } => (None, None),
        };
        if digest.is_some_and(|digest| !script.held.iter().any(|chart| &chart.digest == digest)) {
            return answer(Err(invalid(
                "This session no longer holds the chart. Fetch it again.",
            )));
        }
        let found = |condition: Option<&str>| {
            self.reviews.iter().position(|review| {
                review.condition.as_deref() == condition
                    && review.preview.target == request.target
                    && review.preview.operation == request.intent.kind()
                    && review.chart_digest.as_ref() == digest
                    && review.to_revision == revision
            })
        };
        let own = script.condition.as_deref().and_then(|own| found(Some(own)));
        let Some(index) = own.or_else(|| found(None)) else {
            return answer(Err(missing(&format!("review of {}", request.target.name))));
        };
        let review = &self.reviews[index];
        let mut preview = match &review.invalid {
            Some(refused) if script.schema_invalid => refused.clone(),
            _ => review.preview.clone(),
        };
        if preview.review_id.is_some() {
            script.sequence += 1;
            let id = format!("fixture-helm-review-{}", script.sequence);
            preview.review_id = Some(id.clone());
            script.pending = Some((id, index));
        }
        if request.skip_hooks {
            preview.hooks.clear();
        }
        answer(Ok(preview))
    }

    pub fn start(&self, confirmation: &HelmOperationConfirmation) -> Read<HelmOperationRun> {
        answer(self.submit(confirmation))
    }

    fn submit(
        &self,
        confirmation: &HelmOperationConfirmation,
    ) -> Result<HelmOperationRun, AppError> {
        let mut script = self.script.lock().unwrap();
        let (_, index) = script
            .pending
            .take()
            .filter(|(id, _)| id == &confirmation.review_id)
            .ok_or_else(|| {
                AppError::new(
                    "Nothing was written. Helm operation review is missing, superseded, or already used",
                    AppErrorKind::ConfirmationRequired,
                )
            })?;
        let review = &self.reviews[index];
        if std::mem::take(&mut script.changed) {
            return Err(review.changed.clone().ok_or_else(|| missing("refusal"))?);
        }
        let runs = review.runs.as_ref().ok_or_else(|| missing("run"))?;
        script.submissions += 1;
        let run = match script.next_run.take().as_deref() {
            Some("run-holds") => &runs.running,
            Some("hook-fails") => &runs.hook_fails,
            Some("lost-answer") => &runs.lost_answer,
            _ => &runs.completed,
        };
        let run = named(run, &format!("fixture-helm-run-{}", script.submissions));
        script.runs.insert(0, (run.clone(), index));
        Ok(run)
    }

    pub fn run(&self, request: &HelmOperationRunRequest) -> Read<HelmOperationRun> {
        let script = self.script.lock().unwrap();
        answer(
            script
                .runs
                .iter()
                .find(|(run, _)| run.run_id == request.run_id)
                .map(|(run, _)| run.clone())
                .ok_or_else(|| missing("run")),
        )
    }

    pub fn runs(&self) -> Read<Vec<HelmOperationRun>> {
        let script = self.script.lock().unwrap();
        answer(Ok(script.runs.iter().map(|(run, _)| run.clone()).collect()))
    }

    pub fn stop(&self, request: &HelmOperationRunRequest) -> Read<HelmOperationRun> {
        let mut script = self.script.lock().unwrap();
        let Some((run, review)) = script
            .runs
            .iter_mut()
            .find(|(run, _)| run.run_id == request.run_id)
        else {
            return answer(Err(missing("run")));
        };
        if run.state == PlanRunState::Running
            && let Some(runs) = &self.reviews[*review].runs
        {
            *run = named(&runs.stopped, &run.run_id);
        }
        answer(Ok(run.clone()))
    }

    pub fn chart_sources(&self) -> Read<Vec<HelmChartSource>> {
        answer(Ok(self.script.lock().unwrap().sources.clone()))
    }

    pub fn approve(&self, request: &HelmChartSourceApproval) -> Read<HelmChartSource> {
        let kind = if request.url.starts_with("oci://") {
            HelmChartSourceKind::Registry
        } else {
            HelmChartSourceKind::Repository
        };
        let Some(sample) = self.sources.iter().find(|source| source.kind == kind) else {
            return answer(Err(missing("chart source")));
        };
        let source = HelmChartSource {
            name: request.name.clone(),
            url: request.url.clone(),
            has_credentials: request.username.is_some(),
            ..sample.clone()
        };
        let mut script = self.script.lock().unwrap();
        script.sources.retain(|entry| entry.id != source.id);
        script.sources.push(source.clone());
        answer(Ok(source))
    }

    pub fn remove(&self, request: &HelmChartSourceRequest) -> Read<Vec<HelmChartSource>> {
        let mut script = self.script.lock().unwrap();
        script.sources.retain(|entry| entry.id != request.source_id);
        answer(Ok(script.sources.clone()))
    }

    fn approved(&self, id: &str) -> Result<(), AppError> {
        let script = self.script.lock().unwrap();
        if script.sources.iter().any(|source| source.id == id) {
            Ok(())
        } else {
            Err(invalid("Approve this chart source first."))
        }
    }

    pub fn search(&self, request: &HelmChartSearchRequest) -> Read<HelmChartSearchResult> {
        answer(self.approved(&request.source_id).and_then(|()| {
            let mut result = self.search.clone().ok_or_else(|| missing("chart list"))?;
            let query = request.query.trim().to_lowercase();
            result.charts.retain(|chart| chart.name.contains(&query));
            result.total = result.charts.len();
            Ok(result)
        }))
    }

    pub fn versions(&self, request: &HelmChartVersionsRequest) -> Read<Vec<HelmChartVersion>> {
        answer(
            self.approved(&request.source_id)
                .map(|()| self.versions.clone()),
        )
    }

    pub fn fetch(&self, request: &HelmChartFetchRequest) -> Read<HelmChartDetails> {
        answer(
            self.approved(&request.source_id)
                .and_then(|()| self.hold(&request.version, None)),
        )
    }

    pub fn load(&self, request: &HelmChartFile) -> Read<HelmChartDetails> {
        answer(self.hold("0.2.0", Some(&request.file_name)))
    }

    fn hold(&self, version: &str, file: Option<&str>) -> Result<HelmChartDetails, AppError> {
        let mut chart = self
            .charts
            .iter()
            .find(|chart| chart.chart.version == version)
            .cloned()
            .ok_or_else(|| missing(&format!("chart {version}")))?;
        if let Some(file) = file {
            file.clone_into(&mut chart.origin);
            chart.digest_verified = false;
        }
        self.script.lock().unwrap().held.push(chart.clone());
        Ok(chart)
    }
}

macro_rules! fixture {
    () => {
        fn helm_operation_state(
            &self,
            request: kubecove_lib::models::HelmOperationStateRequest,
        ) -> Read<kubecove_lib::models::HelmOperationState> {
            self.areas.helm_operations.state(&request)
        }
        fn preview_helm_operation(
            &self,
            request: kubecove_lib::models::HelmOperationRequest,
        ) -> Read<kubecove_lib::models::HelmOperationPreview> {
            self.areas.helm_operations.preview(&request)
        }
        fn start_helm_operation(
            &self,
            confirmation: kubecove_lib::models::HelmOperationConfirmation,
        ) -> Read<kubecove_lib::models::HelmOperationRun> {
            self.areas.helm_operations.start(&confirmation)
        }
        fn helm_operation_run(
            &self,
            request: kubecove_lib::models::HelmOperationRunRequest,
        ) -> Read<kubecove_lib::models::HelmOperationRun> {
            self.areas.helm_operations.run(&request)
        }
        fn helm_operation_runs(&self) -> Read<Vec<kubecove_lib::models::HelmOperationRun>> {
            self.areas.helm_operations.runs()
        }
        fn stop_helm_operation_run(
            &self,
            request: kubecove_lib::models::HelmOperationRunRequest,
        ) -> Read<kubecove_lib::models::HelmOperationRun> {
            self.areas.helm_operations.stop(&request)
        }
        fn helm_chart_sources(&self) -> Read<Vec<kubecove_lib::models::HelmChartSource>> {
            self.areas.helm_operations.chart_sources()
        }
        fn approve_helm_chart_source(
            &self,
            request: kubecove_lib::models::HelmChartSourceApproval,
        ) -> Read<kubecove_lib::models::HelmChartSource> {
            self.areas.helm_operations.approve(&request)
        }
        fn remove_helm_chart_source(
            &self,
            request: kubecove_lib::models::HelmChartSourceRequest,
        ) -> Read<Vec<kubecove_lib::models::HelmChartSource>> {
            self.areas.helm_operations.remove(&request)
        }
        fn search_helm_charts(
            &self,
            request: kubecove_lib::models::HelmChartSearchRequest,
        ) -> Read<kubecove_lib::models::HelmChartSearchResult> {
            self.areas.helm_operations.search(&request)
        }
        fn helm_chart_versions(
            &self,
            request: kubecove_lib::models::HelmChartVersionsRequest,
        ) -> Read<Vec<kubecove_lib::models::HelmChartVersion>> {
            self.areas.helm_operations.versions(&request)
        }
        fn fetch_helm_chart(
            &self,
            request: kubecove_lib::models::HelmChartFetchRequest,
        ) -> Read<kubecove_lib::models::HelmChartDetails> {
            self.areas.helm_operations.fetch(&request)
        }
        fn load_helm_chart_file(
            &self,
            request: kubecove_lib::models::HelmChartFile,
        ) -> Read<kubecove_lib::models::HelmChartDetails> {
            self.areas.helm_operations.load(&request)
        }
    };
}
pub(crate) use fixture;
