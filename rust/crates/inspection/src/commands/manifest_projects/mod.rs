//! Offline manifest projects (ADR 0047): inspection, comparison, owner selection and the seam that
//! the Kustomize renderer and `plan_targets` build on.
pub(in crate::commands) mod cluster;
mod compare;
mod fields;
mod kustomize;
mod live;
pub(in crate::commands) mod objects;
mod owner;
pub mod project;
mod reader;
pub(in crate::commands) mod render;
mod schemas;
mod structure;
pub mod yaml;

use self::project::{ProjectFiles, Rendered, invalid};
use crate::models::{
    AppError, AppErrorKind, ManifestCompareRequest, ManifestComparison, ManifestDiagnostic,
    ManifestDiagnosticSeverity, ManifestEntryKind, ManifestEntryRef, ManifestLiveComparison,
    ManifestLiveComparisonRequest, ManifestOwnerRequest, ManifestOwnership,
    ManifestProjectInspection, ManifestProjectRequest, ManifestSchemaCheck, ManifestSchemaState,
    PlanInputFile,
};

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::Semaphore;

pub use reader::read_manifest_project;

/// Projects that are parsed or rendered at the same time, for all users of a server.
static RENDERS: Semaphore = Semaphore::const_new(4);

pub async fn inspect_manifest_project(
    request: ManifestProjectRequest,
) -> Result<ManifestProjectInspection, AppError> {
    let (files, wanted, encoding) = (request.files, request.entry, request.yaml_encoding);
    let (files, rendered, mut inspection) = blocking(move |_| {
        let files = ProjectFiles::new(files)?;
        let structure = structure::structure(&files);
        let selected =
            wanted.or_else(|| structure.entries.first().map(|first| first.entry.clone()));
        let rendered = match &selected {
            Some(entry) => render::render(&files, &structure, entry)?,
            None => Rendered::default(),
        };
        let mut diagnostics = rendered.diagnostics.clone();
        // A broken file can belong to no entry, and then nothing else would name it.
        for (_, found) in structure.documents.values() {
            for diagnostic in found {
                if !rendered.diagnostics.contains(diagnostic) {
                    // It does not stop the selected entry.
                    diagnostics.push(ManifestDiagnostic {
                        severity: ManifestDiagnosticSeverity::Warning,
                        ..diagnostic.clone()
                    });
                }
            }
        }
        let mut objects = Vec::new();
        for object in &rendered.objects {
            objects.extend(objects::project_object(object, encoding)?);
        }
        let inspection = ManifestProjectInspection {
            input_digest: files.digest(),
            entries: structure.entries,
            selected,
            files: structure.files,
            references: structure.references,
            complete: !render::has_errors(&rendered.diagnostics),
            diagnostics,
            objects,
            schemas: ManifestSchemaCheck {
                state: ManifestSchemaState::NotRequested,
                reason: None,
            },
        };
        Ok((files, rendered, inspection))
    })
    .await?;
    if request.check_schemas {
        let (check, found) = schemas::check(&files, &rendered.objects).await?;
        inspection.schemas = check;
        inspection.diagnostics.extend(found);
    }
    inspection
        .diagnostics
        .sort_by_key(|diagnostic| diagnostic.severity);
    Ok(inspection)
}

pub async fn compare_manifest_entries(
    mut request: ManifestCompareRequest,
) -> Result<ManifestComparison, AppError> {
    blocking(move |_| {
        let files = ProjectFiles::new(std::mem::take(&mut request.files))?;
        compare::compare(&files, &structure::structure(&files), &request)
    })
    .await
}

pub async fn resolve_manifest_owner(
    mut request: ManifestOwnerRequest,
) -> Result<ManifestOwnership, AppError> {
    let files = ProjectFiles::new(std::mem::take(&mut request.files))?;
    let metadata = owner::read(&request).await?;
    blocking(move |stop| {
        let structure = structure::structure(&files);
        let evidence = owner::project_evidence(&files, &structure, &request, stop)?;
        Ok(owner::decide(request, &metadata, &evidence))
    })
    .await
}

pub async fn compare_manifest_with_live(
    mut request: ManifestLiveComparisonRequest,
) -> Result<ManifestLiveComparison, AppError> {
    let files = std::mem::take(&mut request.files);
    let (entry, wanted) = (request.entry.clone(), request.object.clone());
    let object = blocking(move |_| {
        let files = ProjectFiles::new(files)?;
        let rendered = render::render(&files, &structure::structure(&files), &entry)?;
        live::find(&rendered.objects, &wanted).cloned()
    })
    .await?;
    live::compare(request, object).await
}

/// The rendered objects a Plan applies, or why the entry cannot be applied as it is.
pub(in crate::commands) async fn render_for_plan(
    files: &[PlanInputFile],
    kustomize_entry: Option<&str>,
) -> Result<(Rendered, Option<ManifestDiagnostic>), AppError> {
    let files = files.to_vec();
    let entry = match kustomize_entry {
        Some(path) => ManifestEntryRef {
            kind: ManifestEntryKind::Kustomize,
            path: path.to_owned(),
        },
        None => ManifestEntryRef {
            kind: ManifestEntryKind::Manifests,
            path: String::new(),
        },
    };
    blocking(move |_| {
        let files = ProjectFiles::new(files)?;
        let structure = structure::structure(&files);
        if entry.kind == ManifestEntryKind::Manifests && structure.manifests.is_empty() {
            return Err(invalid("These files contain no plain manifest"));
        }
        let rendered = render::render(&files, &structure, &entry)?;
        // Errors come first.
        let error = rendered
            .diagnostics
            .first()
            .filter(|_| render::has_errors(&rendered.diagnostics))
            .cloned();
        Ok((rendered, error))
    })
    .await
}

/// Parsing and rendering can take a while for a large project. `work` gets a flag that is set when
/// the request is cancelled or its session ends, because both drop this future.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce(&AtomicBool) -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    fn stopped(error: impl std::error::Error + Send + Sync + 'static) -> AppError {
        AppError::new("Reading the manifests stopped", AppErrorKind::Internal).with_source(error)
    }
    let permit = RENDERS.acquire().await.map_err(stopped)?;
    let stop = Arc::new(AtomicBool::new(false));
    let _stop_on_drop = StopOnDrop(Arc::clone(&stop));
    tokio::task::spawn_blocking(move || {
        // Held until the work ends, also when nobody waits for it.
        let _permit = permit;
        if stop.load(Ordering::Relaxed) {
            return Err(AppError::cancelled());
        }
        work(&stop)
    })
    .await
    .map_err(stopped)?
}

struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::sync::oneshot;

    #[tokio::test]
    async fn a_dropped_request_stops_its_work() {
        let (started, running) = oneshot::channel();
        let (finished, result) = oneshot::channel();
        let request = tokio::spawn(blocking(move |stop| {
            let _ = started.send(());
            for _ in 0..5000 {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let _ = finished.send(stop.load(Ordering::Relaxed));
            Ok(())
        }));
        running.await.unwrap();
        request.abort();
        assert!(result.await.unwrap());
    }
}
