//! Multi-object reviewed Plans (ADR 0045) and Node drain (ADR 0046), exported from
//! `tauri-dev-mock-plans.ts`. A run is a list of frames. Each read shows the next one, so nothing
//! depends on time.
use super::super::*;
use kubecove_lib::models::{
    PlanConfirmation, PlanFailurePolicy, PlanIntent, PlanPreview, PlanRequest, PlanRun,
    PlanRunState,
};
use serde_json::Value;
use std::collections::VecDeque;

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct PlansFixture {
    cases: Vec<PlanCase>,
    #[serde(skip)]
    script: Mutex<Script>,
}

/// What the backend answers to one intent in one state.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlanCase {
    state: String,
    intent: PlanIntent,
    on_failure: PlanFailurePolicy,
    refusal: Option<AppError>,
    preview: Option<PlanPreview>,
    start_error: Option<StartError>,
    frames: Vec<PlanRun>,
    stop_frames: Vec<PlanRun>,
    allow_frames: Vec<PlanRun>,
}

#[derive(Clone, Deserialize)]
struct StartError {
    error: Value,
    /// The run exists although its answer was lost.
    runs: bool,
}

/// What a start of the pending review answers.
struct Pending {
    review_id: String,
    start_error: Option<StartError>,
    frames: Vec<PlanRun>,
    stop_frames: Vec<PlanRun>,
    allow_frames: Vec<PlanRun>,
}

struct Run {
    id: String,
    /// The frame that the last answer showed is first.
    frames: VecDeque<PlanRun>,
    stop_frames: Vec<PlanRun>,
    allow_frames: Vec<PlanRun>,
}

struct Script {
    state: String,
    pending: Option<Pending>,
    /// The newest run is first.
    runs: Vec<Run>,
    starts: u64,
    sequence: u64,
}

impl Default for Script {
    fn default() -> Self {
        Self {
            state: "ready".into(),
            pending: None,
            runs: Vec::new(),
            starts: 0,
            sequence: 0,
        }
    }
}

fn answer<T: Send + 'static>(result: Result<T, AppError>) -> Read<T> {
    Box::pin(async move { result })
}

/// An error without a kind never came from the backend.
fn start_error(error: &Value) -> AppError {
    serde_json::from_value(error.clone()).unwrap_or_else(|_| {
        AppError::new(
            error["message"].as_str().unwrap_or_default(),
            AppErrorKind::Network,
        )
    })
}

impl Run {
    fn shown(&self) -> PlanRun {
        let mut run = self.frames.front().expect("a run has a frame").clone();
        // Every exported frame has the same ID.
        run.run_id.clone_from(&self.id);
        run
    }
}

impl Script {
    fn next_review(&mut self) -> String {
        self.sequence += 1;
        format!("fixture-plan-review-{}", self.sequence)
    }

    fn find(&mut self, run_id: &str) -> Result<&mut Run, AppError> {
        self.runs
            .iter_mut()
            .find(|run| run.id == run_id)
            .ok_or_else(|| {
                AppError::new("This session has no such Plan run.", AppErrorKind::NotFound)
            })
    }
}

// The visual and frame harnesses share the fixture but run no scenarios.
#[allow(dead_code)]
impl PlansFixture {
    /// `configurePlans` of the web mock.
    pub fn configure(&self, state: &str) {
        let mut script = self.script.lock().unwrap();
        match state {
            "budget-allows" => {
                for run in &mut script.runs {
                    run.frames.extend(std::mem::take(&mut run.allow_frames));
                }
            }
            "runs-gone" => script.runs.clear(),
            state => {
                *script = Script {
                    state: state.to_owned(),
                    sequence: script.sequence,
                    ..Default::default()
                }
            }
        }
    }

    /// Start commands that the backend accepted since the last setup.
    pub fn starts(&self) -> u64 {
        self.script.lock().unwrap().starts
    }
}

impl PlansFixture {
    pub fn preview(&self, request: &PlanRequest) -> Read<PlanPreview> {
        let mut script = self.script.lock().unwrap();
        script.pending = None;
        let wanted = serde_json::to_value(&request.intent).unwrap();
        let case = self.cases.iter().find(|case| {
            case.state == script.state
                && case.on_failure == request.on_failure
                && serde_json::to_value(&case.intent).unwrap() == wanted
        });
        let Some(case) = case else {
            return answer(Err(AppError::new(
                format!("No exported Plan for {}: {wanted}", script.state),
                AppErrorKind::NotFound,
            )));
        };
        if let Some(refusal) = &case.refusal {
            return answer(Err(refusal.clone()));
        }
        let mut preview = case.preview.clone().expect("a case has a preview");
        if preview.review_id.is_some() {
            let review_id = script.next_review();
            preview.review_id = Some(review_id.clone());
            script.pending = Some(Pending {
                review_id,
                start_error: case.start_error.clone(),
                frames: case.frames.clone(),
                stop_frames: case.stop_frames.clone(),
                allow_frames: case.allow_frames.clone(),
            });
        }
        answer(Ok(preview))
    }

    /// `registerPlanPreviewMock` of the web mock: a review of another command, which `start_plan`
    /// confirms in the configured state.
    pub fn register(&self, mut preview: PlanPreview, frames: Vec<PlanRun>) -> PlanPreview {
        let mut script = self.script.lock().unwrap();
        script.pending = None;
        if preview.review_id.is_some() {
            let review_id = script.next_review();
            preview.review_id = Some(review_id.clone());
            let start_error = self
                .cases
                .iter()
                .filter(|case| case.state == script.state)
                .find_map(|case| case.start_error.clone());
            script.pending = Some(Pending {
                review_id,
                start_error,
                frames,
                stop_frames: Vec::new(),
                allow_frames: Vec::new(),
            });
        }
        preview
    }

    pub fn start(&self, confirmation: &PlanConfirmation) -> Read<PlanRun> {
        answer(self.started(confirmation))
    }

    fn started(&self, confirmation: &PlanConfirmation) -> Result<PlanRun, AppError> {
        let mut script = self.script.lock().unwrap();
        let pending = script
            .pending
            .take()
            .filter(|pending| pending.review_id == confirmation.review_id)
            .ok_or_else(|| {
                AppError::new(
                    "Nothing was started. The Plan review is missing, superseded, or already used.",
                    AppErrorKind::ConfirmationRequired,
                )
            })?;
        let error = pending.start_error.as_ref();
        if let Some(refused) = error.filter(|error| !error.runs) {
            return Err(start_error(&refused.error));
        }
        script.starts += 1;
        let run = Run {
            id: format!("fixture-plan-run-{}", script.sequence),
            frames: pending.frames.into(),
            stop_frames: pending.stop_frames,
            allow_frames: pending.allow_frames,
        };
        let shown = run.shown();
        script.runs.insert(0, run);
        match pending.start_error {
            Some(lost) => Err(start_error(&lost.error)),
            None => Ok(shown),
        }
    }

    pub fn run(&self, run_id: &str) -> Read<PlanRun> {
        let mut script = self.script.lock().unwrap();
        answer(script.find(run_id).map(|run| {
            if run.frames.len() > 1 {
                run.frames.pop_front();
            }
            run.shown()
        }))
    }

    pub fn runs(&self) -> Read<Vec<PlanRun>> {
        let script = self.script.lock().unwrap();
        answer(Ok(script.runs.iter().map(Run::shown).collect()))
    }

    pub fn stop(&self, run_id: &str) -> Read<PlanRun> {
        let mut script = self.script.lock().unwrap();
        answer(script.find(run_id).map(|run| {
            if run.shown().state == PlanRunState::Running && !run.stop_frames.is_empty() {
                run.frames = std::mem::take(&mut run.stop_frames).into();
                run.allow_frames.clear();
            }
            run.shown()
        }))
    }
}

macro_rules! fixture {
    () => {
        fn preview_plan(
            &self,
            request: kubecove_lib::models::PlanRequest,
        ) -> Read<kubecove_lib::models::PlanPreview> {
            self.areas.plans.preview(&request)
        }
        fn start_plan(
            &self,
            confirmation: kubecove_lib::models::PlanConfirmation,
        ) -> Read<kubecove_lib::models::PlanRun> {
            // A definition review is one that the definitions fixture gave out.
            match self.areas.gitops_definitions.start(&confirmation.review_id) {
                Some(run) => Box::pin(async move { run }),
                None => self.areas.plans.start(&confirmation),
            }
        }
        fn plan_run(
            &self,
            request: kubecove_lib::models::PlanRunRequest,
        ) -> Read<kubecove_lib::models::PlanRun> {
            match self.areas.gitops_definitions.run() {
                Some(run) if run.run_id == request.run_id => Box::pin(async move { Ok(run) }),
                _ => self.areas.plans.run(&request.run_id),
            }
        }
        fn plan_runs(&self) -> Read<Vec<kubecove_lib::models::PlanRun>> {
            self.areas.plans.runs()
        }
        fn stop_plan_run(
            &self,
            request: kubecove_lib::models::PlanRunRequest,
        ) -> Read<kubecove_lib::models::PlanRun> {
            self.areas.plans.stop(&request.run_id)
        }
    };
}
pub(crate) use fixture;
