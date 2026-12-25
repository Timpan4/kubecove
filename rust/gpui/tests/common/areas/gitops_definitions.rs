//! Drafts and reviewed changes of Argo CD and Flux definitions (ADR 0051), exported from
//! `tauri-dev-mock-gitops-definitions.ts` as one answer per subject and state.
use super::super::*;
use kubecove_lib::models::{
    DefinitionIntent, DefinitionPreview, DefinitionRequest, DefinitionRetirementMode,
    DefinitionReview, DefinitionReviewRequest, DefinitionState, DefinitionStateRequest,
    DefinitionTemplate, PlanInputFile, PlanItemOutcomeState, PlanRun, ResourceDetailsFull,
};

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GitopsDefinitionsFixture {
    templates: Vec<DefinitionTemplate>,
    definitions: Vec<DefinitionState>,
    answers: Vec<Answer>,
    start_changed: Option<AppError>,
    #[serde(skip)]
    script: Mutex<Script>,
}

#[derive(Deserialize)]
struct Answer {
    subject: String,
    state: String,
    preview: DefinitionPreview,
    review: Option<DefinitionReview>,
    run: Option<PlanRun>,
}

#[derive(Default)]
struct Script {
    /// Empty reads as `base`.
    state: String,
    writes: u64,
    reviews: u64,
    /// The review ID and the subject it answers.
    pending: Option<(String, String)>,
    run: Option<PlanRun>,
    exported: Vec<String>,
}

fn answer<T: Send + 'static>(result: Result<T, AppError>) -> Read<T> {
    Box::pin(async move { result })
}

fn refused(message: impl Into<String>) -> AppError {
    AppError::new(message.into(), AppErrorKind::Validation)
}

fn subject(intent: &DefinitionIntent) -> String {
    match intent {
        DefinitionIntent::Change { files } => {
            let kinds: Vec<_> = files
                .iter()
                .filter_map(|file| {
                    file.content
                        .lines()
                        .find_map(|line| line.strip_prefix("kind: "))
                })
                .collect();
            format!("change:{}", kinds.join("+"))
        }
        DefinitionIntent::Retire { target, mode } => {
            let mode = match mode {
                DefinitionRetirementMode::Cascade => "cascade",
                DefinitionRetirementMode::Orphan => "orphan",
            };
            format!("retire:{}:{mode}", target.object.kind)
        }
    }
}

// The visual and frame harnesses share the fixture but run no scenarios.
#[allow(dead_code)]
impl GitopsDefinitionsFixture {
    /// `configureGitopsDefinitions` of the web mock.
    pub fn configure(&self, state: &str) {
        let mut script = self.script.lock().unwrap();
        *script = Script {
            state: state.to_owned(),
            reviews: script.reviews,
            ..Default::default()
        };
    }

    pub fn writes(&self) -> u64 {
        self.script.lock().unwrap().writes
    }

    /// File names of the last export.
    pub fn exported(&self) -> Vec<String> {
        self.script.lock().unwrap().exported.clone()
    }

    /// The Plan fixture starts a definition review through this. `None` when it is not one.
    pub fn start(&self, review_id: &str) -> Option<Result<PlanRun, AppError>> {
        let mut script = self.script.lock().unwrap();
        let (_, subject) = script.pending.take_if(|(id, _)| id == review_id)?;
        if script.state == "changed-after-review" {
            return Some(Err(self.start_changed.clone().expect("exported refusal")));
        }
        let run = self
            .find(&subject, &script.state)
            .and_then(|found| found.run.clone().ok_or_else(|| refused("No exported run")));
        if let Ok(run) = &run {
            script.writes += run
                .items
                .iter()
                .filter(|item| {
                    matches!(
                        item.state,
                        PlanItemOutcomeState::Applied | PlanItemOutcomeState::Unconfirmed
                    )
                })
                .count() as u64;
            script.run = Some(run.clone());
        }
        Some(run)
    }

    /// The last definition run, for the Plan fixture's reads.
    pub fn run(&self) -> Option<PlanRun> {
        self.script.lock().unwrap().run.clone()
    }
}

impl GitopsDefinitionsFixture {
    fn find(&self, subject: &str, state: &str) -> Result<&Answer, AppError> {
        let state = if state.is_empty() { "base" } else { state };
        self.answers
            .iter()
            .find(|answer| answer.subject == subject && answer.state == state)
            .ok_or_else(|| refused(format!("No exported definition answer for {subject}")))
    }

    pub(crate) fn templates(&self) -> Read<Vec<DefinitionTemplate>> {
        answer(Ok(self.templates.clone()))
    }

    pub(crate) fn definition(&self, request: DefinitionStateRequest) -> Read<DefinitionState> {
        let found = self
            .definitions
            .iter()
            .find(|state| state.target.object == request.target.object);
        answer(
            found
                .map(|state| DefinitionState {
                    target: request.target,
                    ..state.clone()
                })
                .ok_or_else(|| refused("No exported definition")),
        )
    }

    /// `withDefinitionIdentity` of the web mock: the UID a details read reports for a definition.
    pub(crate) fn identify(&self, read: Read<ResourceDetailsFull>) -> Read<ResourceDetailsFull> {
        if self.script.lock().unwrap().state.is_empty() {
            return read;
        }
        let definitions: Vec<_> = self
            .definitions
            .iter()
            .map(|state| state.target.object.clone())
            .collect();
        Box::pin(async move {
            let mut details = read.await?;
            let summary = &details.summary;
            let known = definitions.iter().any(|object| {
                summary.api_version.as_ref() == Some(&object.api_version)
                    && summary.kind == object.kind
                    && summary.namespace == object.namespace
                    && summary.name == object.name
            });
            if known && summary.uid.is_none() {
                let uid = if summary.kind.starts_with("Application") {
                    format!("mock-uid-{}", summary.name)
                } else {
                    let kind = summary.kind.to_lowercase();
                    format!("mock-uid-flux-{kind}-{}", summary.name)
                };
                details.summary.uid = Some(uid);
            }
            Ok(details)
        })
    }

    pub(crate) fn preview(&self, request: &DefinitionRequest) -> Read<DefinitionPreview> {
        let script = self.script.lock().unwrap();
        answer(
            self.find(&subject(&request.intent), &script.state)
                .map(|found| found.preview.clone()),
        )
    }

    pub(crate) fn review(&self, request: &DefinitionReviewRequest) -> Read<DefinitionReview> {
        answer(self.reviewed(request))
    }

    fn reviewed(&self, request: &DefinitionReviewRequest) -> Result<DefinitionReview, AppError> {
        let mut script = self.script.lock().unwrap();
        script.pending = None;
        let subject = subject(&request.definition.intent);
        let found = self.find(&subject, &script.state)?;
        if script.state == "changed-before-review"
            || request.target_digest != found.preview.target_digest
        {
            return Err(refused(
                "The affected objects changed since the preview. Preview the change again.",
            ));
        }
        let mut review = found.review.clone().ok_or_else(|| {
            refused(
                found
                    .preview
                    .direct_blocked_reason
                    .clone()
                    .unwrap_or_default(),
            )
        })?;
        script.reviews += 1;
        let id = format!("fixture-definition-review-{}", script.reviews);
        review.plan.review_id = Some(id.clone());
        script.pending = Some((id, subject));
        Ok(review)
    }

    pub(crate) fn export(&self, files: Vec<PlanInputFile>) -> Read<bool> {
        self.script.lock().unwrap().exported = files.into_iter().map(|file| file.path).collect();
        answer(Ok(true))
    }
}

macro_rules! fixture {
    () => {
        fn gitops_definition_templates(
            &self,
        ) -> Read<Vec<kubecove_lib::models::DefinitionTemplate>> {
            self.areas.gitops_definitions.templates()
        }
        fn gitops_definition(
            &self,
            request: kubecove_lib::models::DefinitionStateRequest,
        ) -> Read<kubecove_lib::models::DefinitionState> {
            self.areas.gitops_definitions.definition(request)
        }
        fn preview_gitops_definition(
            &self,
            request: kubecove_lib::models::DefinitionRequest,
        ) -> Read<kubecove_lib::models::DefinitionPreview> {
            self.areas.gitops_definitions.preview(&request)
        }
        fn review_gitops_definition(
            &self,
            request: kubecove_lib::models::DefinitionReviewRequest,
        ) -> Read<kubecove_lib::models::DefinitionReview> {
            self.areas.gitops_definitions.review(&request)
        }
        fn export_gitops_definitions(
            &self,
            files: Vec<kubecove_lib::models::PlanInputFile>,
        ) -> Read<bool> {
            self.areas.gitops_definitions.export(files)
        }
    };
}
pub(crate) use fixture;
