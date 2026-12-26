//! Diagnostics and the work budget of one render.

use crate::commands::helpers::YamlBudget;
use crate::models::{
    ManifestDiagnostic, ManifestDiagnosticCode, ManifestDiagnosticSeverity, PlanItemOrigin,
    PlanObjectRef,
};

/// Bytes one render may read, copy or create. Overlays can multiply small files, so the total is
/// counted before each copy.
const WORK_BUDGET_BYTES: usize = 64 * 1024 * 1024;
const MAX_DIAGNOSTICS: usize = 500;

/// What the renders that share it may still use.
#[derive(Debug)]
pub struct Budget {
    work: usize,
    /// For parsing, before the work budget can see the size of a value.
    pub(super) yaml: YamlBudget,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            work: WORK_BUDGET_BYTES,
            yaml: YamlBudget::default(),
        }
    }
}

impl Budget {
    /// A render reached a limit, so another one cannot finish either.
    pub fn is_spent(&self) -> bool {
        self.work == 0 || self.yaml.is_exceeded()
    }
}

/// A limit is reached. The render stops and returns no objects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Halt;

/// A place in a kustomization or another project file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Location {
    pub origin: PlanItemOrigin,
    pub field_path: Option<String>,
}

#[derive(Debug)]
pub(super) struct Report {
    pub diagnostics: Vec<ManifestDiagnostic>,
    pub budget: Budget,
}

impl Report {
    pub(super) fn new(budget: Budget) -> Self {
        Self {
            diagnostics: Vec::new(),
            budget,
        }
    }

    pub(super) fn add(
        &mut self,
        severity: ManifestDiagnosticSeverity,
        code: ManifestDiagnosticCode,
        message: impl Into<String>,
        location: &Location,
        object: Option<PlanObjectRef>,
    ) {
        if self.diagnostics.len() >= MAX_DIAGNOSTICS {
            // An error marks the render as partial, so the first one must not get lost behind
            // warnings.
            let is_first_error = severity == ManifestDiagnosticSeverity::Error
                && self
                    .diagnostics
                    .iter()
                    .all(|diagnostic| diagnostic.severity != ManifestDiagnosticSeverity::Error);
            if !is_first_error {
                return;
            }
            self.diagnostics.pop();
        }
        self.diagnostics.push(ManifestDiagnostic {
            severity,
            code,
            message: message.into(),
            origin: Some(location.origin.clone()),
            field_path: location.field_path.clone(),
            object,
        });
    }

    pub(super) fn error(
        &mut self,
        code: ManifestDiagnosticCode,
        message: impl Into<String>,
        location: &Location,
    ) {
        self.add(
            ManifestDiagnosticSeverity::Error,
            code,
            message,
            location,
            None,
        );
    }

    pub(super) fn object_error(
        &mut self,
        code: ManifestDiagnosticCode,
        message: impl Into<String>,
        location: &Location,
        object: PlanObjectRef,
    ) {
        self.add(
            ManifestDiagnosticSeverity::Error,
            code,
            message,
            location,
            Some(object),
        );
    }

    /// Reports the limit and stops the render. It is always reported, so a full list makes room.
    pub(super) fn halt(&mut self, message: &str, location: &Location) -> Halt {
        self.diagnostics.truncate(MAX_DIAGNOSTICS - 1);
        self.error(ManifestDiagnosticCode::LimitExceeded, message, location);
        Halt
    }

    pub(super) fn charge(&mut self, bytes: usize, location: &Location) -> Result<(), Halt> {
        if let Some(left) = self.budget.work.checked_sub(bytes) {
            self.budget.work = left;
            return Ok(());
        }
        self.budget.work = 0;
        Err(self.halt(
            "The kustomization expands to more data than KubeCove renders.",
            location,
        ))
    }
}
