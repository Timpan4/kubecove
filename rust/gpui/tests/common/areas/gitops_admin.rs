//! Argo CD and Flux administration (ADR 0054), exported by `export-gitops-admin.ts` per mock mode.
use super::super::*;
use kubecove_lib::models::{
    ArgoAdminInventory, FluxAdminExport, FluxAdminExportRequest, FluxAdminInventory,
    FluxExportFile, FluxExportPurpose, GitOpsAdminChange, GitOpsAdminRequest, GitOpsSharedFailures,
    PlanPreview, PlanRun,
};

#[derive(Default, Deserialize)]
pub struct GitopsAdminFixture {
    #[serde(default)]
    pub modes: HashMap<String, Mode>,
    #[serde(default)]
    previews: Vec<Reviewed>,
    #[serde(default)]
    exports: Vec<FluxAdminExport>,
    /// What an upgrade answers in the mode `noFluxOperator`: steps and no file.
    #[serde(default, rename = "upgradeSteps")]
    upgrade_steps: Option<FluxAdminExport>,
    /// Empty means `base`.
    #[serde(skip)]
    pub mode: Mutex<String>,
}

#[derive(Clone, Deserialize)]
pub struct Mode {
    pub failures: GitOpsSharedFailures,
    pub argo: ArgoAdminInventory,
    pub flux: FluxAdminInventory,
}

#[derive(Deserialize)]
struct Reviewed {
    change: GitOpsAdminChange,
    preview: PlanPreview,
    /// The run that a confirmation starts.
    frames: Vec<PlanRun>,
}

impl GitopsAdminFixture {
    pub fn current(&self) -> Mode {
        let mode = self.mode.lock().unwrap();
        let mode = if mode.is_empty() {
            "base"
        } else {
            mode.as_str()
        };
        self.modes[mode].clone()
    }

    /// The review and the frames of its run.
    pub fn preview(
        &self,
        request: &GitOpsAdminRequest,
    ) -> Result<(PlanPreview, Vec<PlanRun>), AppError> {
        self.previews
            .iter()
            .find(|reviewed| reviewed.change == request.change)
            .map(|reviewed| (reviewed.preview.clone(), reviewed.frames.clone()))
            .ok_or_else(|| missing("administration review"))
    }

    pub fn export(&self, request: &FluxAdminExportRequest) -> Result<FluxAdminExport, AppError> {
        let steps_only = request.purpose == FluxExportPurpose::Upgrade
            && *self.mode.lock().unwrap() == "noFluxOperator";
        if steps_only {
            return self
                .upgrade_steps
                .clone()
                .ok_or_else(|| missing("Flux upgrade steps"));
        }
        self.exports
            .iter()
            .find(|export| export.purpose == request.purpose)
            .cloned()
            .ok_or_else(|| missing("Flux export"))
    }

    /// Saves only what an export returned, so an answer proves that the files arrived unchanged.
    pub fn save(&self, files: &[FluxExportFile]) -> Result<Option<String>, AppError> {
        self.exports
            .iter()
            .any(|export| export.files == files)
            .then(|| Some("/picked/fleet".to_owned()))
            .ok_or_else(|| missing("Flux files like these"))
    }
}

fn missing(what: &str) -> AppError {
    AppError::new(format!("No exported {what}"), AppErrorKind::NotFound)
}

macro_rules! fixture {
    () => {
        fn gitops_shared_failures(
            &self,
            context: String,
            _namespaces: Vec<String>,
        ) -> Read<kubecove_lib::models::GitOpsSharedFailures> {
            let found = self.areas.gitops_admin.current().failures;
            self.timing
                .read("get_gitops_shared_failures", &context, "", found)
        }
        fn argo_admin_inventory(
            &self,
            context: String,
            _namespaces: Vec<String>,
        ) -> Read<kubecove_lib::models::ArgoAdminInventory> {
            let found = self.areas.gitops_admin.current().argo;
            self.timing
                .read("get_argo_admin_inventory", &context, "", found)
        }
        fn flux_admin_inventory(
            &self,
            context: String,
            _namespaces: Vec<String>,
        ) -> Read<kubecove_lib::models::FluxAdminInventory> {
            let found = self.areas.gitops_admin.current().flux;
            self.timing
                .read("get_flux_admin_inventory", &context, "", found)
        }
        fn preview_gitops_administration(
            &self,
            request: kubecove_lib::models::GitOpsAdminRequest,
        ) -> Read<kubecove_lib::models::PlanPreview> {
            let result = self
                .areas
                .gitops_admin
                .preview(&request)
                .map(|(preview, frames)| self.areas.plans.register(preview, frames));
            Box::pin(async move { result })
        }
        fn export_flux_administration(
            &self,
            request: kubecove_lib::models::FluxAdminExportRequest,
        ) -> Read<kubecove_lib::models::FluxAdminExport> {
            let result = self.areas.gitops_admin.export(&request);
            Box::pin(async move { result })
        }
        fn save_flux_administration(
            &self,
            files: Vec<kubecove_lib::models::FluxExportFile>,
        ) -> Read<Option<String>> {
            let result = self.areas.gitops_admin.save(&files);
            Box::pin(async move { result })
        }
    };
}
pub(crate) use fixture;
