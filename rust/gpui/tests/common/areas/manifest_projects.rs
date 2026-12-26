//! Offline manifest projects and Kustomize rendering (ADR 0047), exported from
//! `tauri-dev-mock-manifest-projects.ts`. `configure` selects the scripted state.
use super::super::*;
use kubecove_gpui::backend::{ManifestSource, PickedManifests};
use kubecove_lib::models::{
    ManifestCompareRequest, ManifestCompareSource, ManifestComparison, ManifestEntryRef,
    ManifestLiveComparison, ManifestLiveComparisonRequest, ManifestOwnerRequest, ManifestOwnership,
    ManifestProjectFiles, ManifestProjectInspection, ManifestProjectRequest, PlanInputFile,
    PlanObjectRef,
};

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ManifestProjectsFixture {
    picked: Option<ManifestProjectFiles>,
    states: Vec<ProjectState>,
    /// Index into `states`. The first one is `base`.
    #[serde(skip)]
    current: Mutex<usize>,
    /// Files that a scenario changed on disk after they were picked.
    #[serde(skip)]
    changed: Mutex<Vec<PlanInputFile>>,
    /// The file that a scenario made unreadable.
    #[serde(skip)]
    lost: Mutex<Option<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectState {
    state: String,
    inspections: Vec<Inspection>,
    comparisons: Vec<Comparison>,
    owner: Option<ManifestOwnership>,
    owner_without_project: Option<ManifestOwnership>,
    owner_error: Option<AppError>,
    live: Vec<Live>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Inspection {
    entry: ManifestEntryRef,
    check_schemas: bool,
    result: ManifestProjectInspection,
}

#[derive(Deserialize)]
struct Comparison {
    left: ManifestCompareSource,
    right: ManifestCompareSource,
    result: ManifestComparison,
}

#[derive(Deserialize)]
struct Live {
    entry: ManifestEntryRef,
    object: PlanObjectRef,
    result: ManifestLiveComparison,
}

impl ManifestProjectsFixture {
    pub fn configure(&self, state: &str) {
        let index = self
            .states
            .iter()
            .position(|known| known.state == state)
            .unwrap_or_else(|| panic!("unknown manifest project state {state}"));
        *self.current.lock().unwrap() = index;
    }

    fn answer<T: Send + 'static>(
        &self,
        find: impl FnOnce(&ProjectState) -> Option<Result<T, AppError>>,
    ) -> Read<T> {
        let current = *self.current.lock().unwrap();
        let answer = self.states.get(current).and_then(find).unwrap_or_else(|| {
            Err(AppError::new(
                "The fixture has no such manifest project answer",
                AppErrorKind::Validation,
            ))
        });
        Box::pin(async move { answer })
    }

    /// Both dialogs return the sample project.
    pub fn pick(&self) -> Read<Option<PickedManifests>> {
        let picked = self.picked.clone().map(|files| PickedManifests {
            source: ManifestSource::new(Vec::new()),
            files,
        });
        Box::pin(async move { Ok(picked) })
    }

    pub fn change(&self, path: &str, content: &str) {
        self.changed.lock().unwrap().push(PlanInputFile {
            path: path.into(),
            content: content.into(),
        });
    }

    pub fn lose(&self, path: &str) {
        *self.lost.lock().unwrap() = Some(path.into());
    }

    /// The picked files as they are on disk now. The scripted answers stay the same.
    pub fn read(&self) -> Read<ManifestProjectFiles> {
        let io = |message: String| AppError::new(message, AppErrorKind::Io);
        let lost = self.lost.lock().unwrap().clone();
        let read = match (lost, self.picked.clone()) {
            (Some(path), _) => Err(io(format!("{path} could not be read"))),
            (None, None) => Err(io("The fixture has no project".into())),
            (None, Some(mut picked)) => {
                for change in self.changed.lock().unwrap().iter() {
                    let mut files = picked.files.iter_mut();
                    let file = files.find(|file| file.path == change.path);
                    file.expect("a picked file")
                        .content
                        .clone_from(&change.content);
                }
                Ok(picked)
            }
        };
        Box::pin(async move { read })
    }

    pub fn inspect(&self, request: &ManifestProjectRequest) -> Read<ManifestProjectInspection> {
        self.answer(|state| {
            state
                .inspections
                .iter()
                .find(|known| {
                    known.check_schemas == request.check_schemas
                        && request
                            .entry
                            .as_ref()
                            .is_none_or(|entry| *entry == known.entry)
                })
                .map(|known| Ok(known.result.clone()))
        })
    }

    pub fn compare(&self, request: &ManifestCompareRequest) -> Read<ManifestComparison> {
        self.answer(|state| {
            state
                .comparisons
                .iter()
                .find(|known| known.left == request.left && known.right == request.right)
                .map(|known| Ok(known.result.clone()))
        })
    }

    pub fn owner(&self, request: ManifestOwnerRequest) -> Read<ManifestOwnership> {
        self.answer(|state| {
            let owner = if request.files.is_empty() {
                &state.owner_without_project
            } else {
                &state.owner
            };
            match (owner, &state.owner_error) {
                (_, Some(error)) => Some(Err(error.clone())),
                (Some(owner), None) => Some(Ok(ManifestOwnership {
                    object: request.object,
                    field: request.field,
                    ..owner.clone()
                })),
                (None, None) => None,
            }
        })
    }

    pub fn live(&self, request: &ManifestLiveComparisonRequest) -> Read<ManifestLiveComparison> {
        self.answer(|state| {
            state
                .live
                .iter()
                .find(|known| known.entry == request.entry && known.object == request.object)
                .map(|known| Ok(known.result.clone()))
        })
    }
}

/// The `Backend` methods of `Fixture` that this area answers.
macro_rules! fixture {
    () => {
        fn pick_manifest_project(
            &self,
            _pick: kubecove_gpui::backend::ManifestPick,
        ) -> Read<Option<kubecove_gpui::backend::PickedManifests>> {
            self.areas.manifest_projects.pick()
        }
        fn read_manifest_source(
            &self,
            _source: kubecove_gpui::backend::ManifestSource,
        ) -> Read<kubecove_lib::models::ManifestProjectFiles> {
            self.areas.manifest_projects.read()
        }
        fn inspect_manifest_project(
            &self,
            request: kubecove_lib::models::ManifestProjectRequest,
        ) -> Read<kubecove_lib::models::ManifestProjectInspection> {
            self.areas.manifest_projects.inspect(&request)
        }
        fn compare_manifest_entries(
            &self,
            request: kubecove_lib::models::ManifestCompareRequest,
        ) -> Read<kubecove_lib::models::ManifestComparison> {
            self.areas.manifest_projects.compare(&request)
        }
        fn resolve_manifest_owner(
            &self,
            request: kubecove_lib::models::ManifestOwnerRequest,
        ) -> Read<kubecove_lib::models::ManifestOwnership> {
            self.areas.manifest_projects.owner(request)
        }
        fn compare_manifest_with_live(
            &self,
            request: kubecove_lib::models::ManifestLiveComparisonRequest,
        ) -> Read<kubecove_lib::models::ManifestLiveComparison> {
            self.areas.manifest_projects.live(&request)
        }
    };
}
pub(crate) use fixture;
