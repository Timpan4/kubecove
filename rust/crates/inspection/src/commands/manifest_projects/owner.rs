//! Names the source to edit for a live object. Only metadata is read, so a Secret stays unread.
use super::cluster::served_kind;
use super::fields::{Step, find, owns, parse_path};
use super::kustomize::Budget;
use super::objects::{group_of, object_ref, same_kind_and_name, title};
use super::project::{ProjectFiles, invalid, join};
use super::render::{has_errors, render_within};
use super::structure::{SourceObject, SourcePath, Structure};
use super::yaml::{field_line, origin};
use crate::commands::ClusterAccess;
use crate::commands::helpers::{git_ops_claims, validate_namespace, validate_path_segment};
use crate::models::{
    AppError, AppErrorKind, ManifestEditRoute, ManifestEditRouteKind, ManifestEntryKind,
    ManifestEntryRef, ManifestEvidenceBasis, ManifestOwnerCandidate, ManifestOwnerDecision,
    ManifestOwnerEvidence, ManifestOwnerKind, ManifestOwnerRequest, ManifestOwnership,
    PlanItemOrigin, PlanObjectRef,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use std::sync::atomic::{AtomicBool, Ordering};

const HELM_NAME: &str = "meta.helm.sh/release-name";
const HELM_NAMESPACE: &str = "meta.helm.sh/release-namespace";
const LAST_APPLIED: &str = "kubectl.kubernetes.io/last-applied-configuration";

/// Reads the metadata of the live object and refuses one that replaced the selected object.
pub(super) async fn read(request: &ManifestOwnerRequest) -> Result<ObjectMeta, AppError> {
    let object = &request.object.object;
    validate_path_segment(&object.name, "name")?;
    validate_namespace(object.namespace.as_deref())?;
    let client = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?
        .read_client(&request.cluster_context)
        .await?;
    let api = served_kind(&client, object)
        .await?
        .and_then(|kind| kind.api(client, object.namespace.as_deref()))
        .ok_or_else(|| {
            invalid(format!(
                "This cluster does not serve {} {} at that scope",
                object.api_version, object.kind
            ))
        })?;
    let metadata = api.get_metadata(&object.name).await?.metadata;
    if metadata.uid.as_deref() != Some(request.object.uid.as_str()) {
        return Err(AppError::new(
            "Another object now has this name. Open it again.",
            AppErrorKind::InvalidResource,
        ));
    }
    Ok(metadata)
}

/// Entries with errors that are named one by one.
const MAX_NAMED_ENTRIES: usize = 5;

/// An entry that renders the object, or one that can be the object.
struct Match {
    entry: ManifestEntryRef,
    /// The place to edit.
    place: PlanItemOrigin,
    /// The live object has a namespace and the rendered one names none.
    without_namespace: bool,
}

/// What the open project says about the object.
#[derive(Default)]
pub(super) struct ProjectEvidence {
    renders: Vec<Match>,
    sources: Vec<SourceObject>,
    /// The name and `values.yaml` of each chart.
    charts: Vec<(String, String)>,
    /// What the project may hold that was not found.
    gaps: Vec<String>,
}

/// Renders every entry within one budget. `stop` ends it between two entries.
pub(super) fn project_evidence(
    files: &ProjectFiles,
    structure: &Structure,
    request: &ManifestOwnerRequest,
    stop: &AtomicBool,
) -> Result<ProjectEvidence, AppError> {
    let wanted = &request.object.object;
    let path = request.field.as_deref();
    let steps = path.and_then(parse_path);
    let mut renders = Vec::new();
    let mut budget = Budget::default();
    let mut broken = Vec::new();
    let mut unchecked = 0_usize;
    for entry in &structure.entries {
        if stop.load(Ordering::Relaxed) {
            return Err(AppError::cancelled());
        }
        // A base is edited through the overlay that uses it, or directly when nothing uses it.
        if entry.used_by_entry || entry.entry.kind == ManifestEntryKind::HelmChart {
            continue;
        }
        // Plain manifests are already parsed and need no budget.
        if entry.entry.kind == ManifestEntryKind::Kustomize && budget.is_spent() {
            unchecked += 1;
            continue;
        }
        let Ok(rendered) = render_within(files, structure, &entry.entry, &mut budget) else {
            continue;
        };
        if has_errors(&rendered.diagnostics) {
            broken.push(entry_name(&entry.entry));
        }
        let find_in = |namespace: Option<&str>| {
            rendered.objects.iter().find(|object| {
                object_ref(&object.value).is_some_and(|object| {
                    same_kind_and_name(&object, wanted) && object.namespace.as_deref() == namespace
                })
            })
        };
        let exact = find_in(wanted.namespace.as_deref());
        let Some(object) = exact.or_else(|| find_in(None)) else {
            continue;
        };
        let overlay = (entry.entry.kind == ManifestEntryKind::Kustomize)
            .then(|| {
                overlay_place(
                    files,
                    structure,
                    &entry.entry.path,
                    wanted,
                    path?,
                    steps.as_deref()?,
                )
            })
            .flatten();
        let place = overlay.unwrap_or_else(|| {
            let mut place = object.origin.clone();
            if let (Some(text), Some(line), Some(field)) =
                (files.get(&place.path), place.line, path)
            {
                place.line = Some(field_line(text, line, field));
            }
            place
        });
        renders.push(Match {
            entry: entry.entry.clone(),
            place,
            without_namespace: exact.is_none(),
        });
    }
    Ok(ProjectEvidence {
        gaps: project_gaps(&broken, unchecked),
        renders,
        sources: structure.sources.clone(),
        charts: structure
            .entries
            .iter()
            .filter(|entry| entry.entry.kind == ManifestEntryKind::HelmChart)
            .map(|entry| (entry.label.clone(), join(&entry.entry.path, "values.yaml")))
            .filter(|(_, values)| files.contains(values))
            .collect(),
    })
}

fn entry_name(entry: &ManifestEntryRef) -> String {
    match entry.kind {
        ManifestEntryKind::Kustomize if entry.path.is_empty() => {
            "The overlay in the project root".to_owned()
        }
        ManifestEntryKind::Kustomize => format!("Overlay {}", entry.path),
        _ => "The plain manifests".to_owned(),
    }
}

/// `broken` names the entries with errors. `unchecked` counts those the budget did not reach.
fn project_gaps(broken: &[String], unchecked: usize) -> Vec<String> {
    let mut gaps: Vec<_> = broken
        .iter()
        .take(MAX_NAMED_ENTRIES)
        .map(|name| format!("{name} rendered with errors, so objects may be missing."))
        .collect();
    if let Some(more @ 1..) = broken.len().checked_sub(MAX_NAMED_ENTRIES) {
        gaps.push(format!(
            "More entries rendered with errors ({more}), so objects may be missing."
        ));
    }
    if unchecked > 0 {
        gaps.push(format!(
            "The overlays need more data than KubeCove renders at once. Overlays not checked: {unchecked}."
        ));
    }
    gaps
}

/// The overlay's own patch or transformer that sets the field, before the base it changes.
fn overlay_place(
    files: &ProjectFiles,
    structure: &Structure,
    entry: &str,
    wanted: &PlanObjectRef,
    field: &str,
    steps: &[Step],
) -> Option<PlanItemOrigin> {
    let kustomization = files.kustomization(entry)?;
    for path in structure.closure(entry) {
        // Files of the base are the fallback.
        if !super::project::is_below(path, entry) || path == kustomization {
            continue;
        }
        let Some((documents, _)) = structure.documents.get(path) else {
            continue;
        };
        for document in documents {
            let patches = object_ref(&document.value)
                .is_some_and(|object| same_kind_and_name(&object, wanted))
                && find(&document.value, steps).is_some();
            if patches {
                let line = field_line(files.get(path)?, document.line, field);
                return Some(origin(path, line));
            }
        }
    }
    let transformer = match steps.last()? {
        Step::Key(key) if key == "image" => "images",
        Step::Key(key) if key == "replicas" => "replicas",
        _ => return None,
    };
    let text = files.get(&kustomization)?;
    let line = text
        .lines()
        .position(|line| line.starts_with(transformer))
        .and_then(|index| u32::try_from(index + 1).ok())?;
    Some(origin(&kustomization, line))
}

pub(super) fn decide(
    request: ManifestOwnerRequest,
    metadata: &ObjectMeta,
    project: &ProjectEvidence,
) -> ManifestOwnership {
    let object = &request.object.object;
    let mut gaps = Vec::new();
    let mut doubted = Vec::new();
    let mut candidates = controllers(object, metadata, project, &mut gaps, &mut doubted);
    if let Some(helm) = helm_release(metadata, project) {
        let flux_release = candidates.iter_mut().find(|candidate| {
            candidate
                .controller
                .as_ref()
                .is_some_and(|controller| controller.kind == "HelmRelease")
        });
        match flux_release {
            // Flux installs through Helm, so both records describe one source.
            Some(flux) => {
                flux.release = helm.release;
                flux.evidence.extend(helm.evidence);
            }
            None => candidates.push(helm),
        }
    }
    let rivals = same_path_sources(project, &candidates);
    candidates.extend(rivals);
    let controlled = candidates
        .iter()
        .any(|candidate| candidate.controller.is_some());
    for found in &project.renders {
        let (entry, place) = (&found.entry, &found.place);
        let name = match entry.kind {
            ManifestEntryKind::Kustomize => entry_name(entry),
            _ => place.path.clone(),
        };
        let what = if found.without_namespace {
            "an object with this kind and name but no namespace"
        } else {
            "this object"
        };
        // In doubt, the file and the controller compete.
        if controlled && !doubted.contains(place) {
            let linked = candidates
                .iter()
                .any(|candidate| candidate.source.as_ref() == Some(place));
            if !linked {
                gaps.push(format!(
                    "{name} in the open project also renders {what}. KubeCove cannot confirm that its controller uses that file."
                ));
            }
            continue;
        }
        if found.without_namespace {
            gaps.push(format!(
                "{name} names no namespace for this object, so it may be meant for another one."
            ));
        }
        candidates.push(ManifestOwnerCandidate {
            kind: if entry.kind == ManifestEntryKind::Kustomize {
                ManifestOwnerKind::KustomizeOverlay
            } else {
                ManifestOwnerKind::StandaloneManifest
            },
            controller: None,
            release: None,
            source: Some(place.clone()),
            evidence: vec![ManifestOwnerEvidence {
                basis: ManifestEvidenceBasis::ProjectFile,
                detail: format!("{name} renders {what}."),
                field: None,
                origin: Some(place.clone()),
            }],
        });
    }
    field_managers(&request, metadata, &mut candidates, &mut gaps);
    if let Some(owner) = metadata
        .owner_references
        .iter()
        .flatten()
        .find(|owner| owner.controller == Some(true))
    {
        gaps.push(format!(
            "{} {} controls this object. Change its source instead.",
            owner.kind, owner.name
        ));
    }
    if candidates.is_empty() {
        let applied = metadata
            .annotations
            .as_ref()
            .is_some_and(|annotations| annotations.contains_key(LAST_APPLIED));
        gaps.push(if applied {
            "kubectl applied this object from a file, and no open file renders it.".to_owned()
        } else {
            "The object has no label, annotation or project file that names its source.".to_owned()
        });
    }
    gaps.extend(project.gaps.iter().cloned());
    let decision = match candidates.len() {
        0 => ManifestOwnerDecision::Unknown,
        1 => ManifestOwnerDecision::Decided,
        _ => ManifestOwnerDecision::Ambiguous,
    };
    ManifestOwnership {
        routes: routes(&candidates),
        object: request.object,
        field: request.field,
        decision,
        candidates,
        gaps,
    }
}

fn controllers(
    object: &PlanObjectRef,
    metadata: &ObjectMeta,
    project: &ProjectEvidence,
    gaps: &mut Vec<String>,
    doubted: &mut Vec<PlanItemOrigin>,
) -> Vec<ManifestOwnerCandidate> {
    let claims = git_ops_claims(metadata, group_of(&object.api_version), &object.kind);
    if claims.foreign_tracking_id.is_some() {
        gaps.push(
            "The Argo CD tracking annotation names another object, so it was ignored.".into(),
        );
    }
    claims
        .claims
        .iter()
        .map(|claim| {
            let (kind, api_version, owner) = match claim.kind {
                "Application" => (
                    ManifestOwnerKind::ArgoSource,
                    "argoproj.io/v1alpha1",
                    "Argo CD Application",
                ),
                "HelmRelease" => (
                    ManifestOwnerKind::FluxSource,
                    "helm.toolkit.fluxcd.io/v2",
                    "Flux HelmRelease",
                ),
                _ => (
                    ManifestOwnerKind::FluxSource,
                    "kustomize.toolkit.fluxcd.io/v1",
                    "Flux Kustomization",
                ),
            };
            let controller = PlanObjectRef {
                api_version: api_version.to_owned(),
                kind: claim.kind.to_owned(),
                namespace: claim.namespace.clone(),
                name: claim.name.clone(),
            };
            let mut evidence = vec![ManifestOwnerEvidence {
                basis: ManifestEvidenceBasis::LiveMetadata,
                detail: format!("{owner} {} claims this object.", claim.name),
                field: Some(claim.field()),
                origin: None,
            }];
            let source = controller_source(&controller, project, &mut evidence, gaps, doubted);
            ManifestOwnerCandidate {
                kind,
                controller: Some(controller),
                release: None,
                source,
                evidence,
            }
        })
        .collect()
}

fn definitions<'a>(
    controller: &PlanObjectRef,
    project: &'a ProjectEvidence,
) -> Vec<&'a SourceObject> {
    let fits = |source: &&SourceObject| {
        same_kind_and_name(&source.object, controller)
            // An Argo CD claim names no namespace, and a file can leave it out.
            && (controller.namespace.is_none()
                || source.object.namespace.is_none()
                || source.object.namespace == controller.namespace)
    };
    project.sources.iter().filter(fits).collect()
}

/// The path that leads from a source to a project file, and the place to edit there.
fn path_match<'a>(
    source: &'a SourceObject,
    project: &ProjectEvidence,
) -> Option<(&'a SourcePath, PlanItemOrigin)> {
    let rendered = source.directory.as_ref().and_then(|directory| {
        let found = project
            .renders
            .iter()
            .find(|found| found.entry.path == directory.path)?;
        Some((directory, found.place.clone()))
    });
    // The last values file wins in Helm.
    rendered.or_else(|| {
        let values = source.values.last()?;
        Some((values, origin(&values.path, 1)))
    })
}

/// Whether another path in the project comes from another repository. The open project is a copy
/// of one of them, and nothing says which.
fn has_other_repository(path: &SourcePath, project: &ProjectEvidence) -> bool {
    path.repository.is_some()
        && project
            .sources
            .iter()
            .flat_map(|source| source.values.iter().chain(&source.directory))
            .any(|other| other.repository.is_some() && other.repository != path.repository)
}

fn path_name(path: &SourcePath) -> &str {
    if path.path.is_empty() {
        "the project root"
    } else {
        &path.path
    }
}

/// The project file the controller's own definition names, when the project has that definition.
/// A path is weak evidence, so a doubt about the repository picks no file.
fn controller_source(
    controller: &PlanObjectRef,
    project: &ProjectEvidence,
    evidence: &mut Vec<ManifestOwnerEvidence>,
    gaps: &mut Vec<String>,
    doubted: &mut Vec<PlanItemOrigin>,
) -> Option<PlanItemOrigin> {
    let source = match definitions(controller, project)[..] {
        [] => return None,
        [source] => source,
        _ => {
            gaps.push(format!(
                "The open project defines {} more than once, so KubeCove chose no file.",
                title(controller)
            ));
            return None;
        }
    };
    let name = title(&source.object);
    evidence.push(ManifestOwnerEvidence {
        basis: ManifestEvidenceBasis::ProjectFile,
        detail: format!("The open project defines {name}."),
        field: None,
        origin: Some(source.origin.clone()),
    });
    let Some((path, place)) = path_match(source, project) else {
        return Some(source.origin.clone());
    };
    if has_other_repository(path, project) {
        gaps.push(format!(
            "The sources in the open project use different repositories, so KubeCove cannot tell whether {name} uses {} from this project.",
            path_name(path)
        ));
        doubted.push(place);
        return None;
    }
    evidence.push(ManifestOwnerEvidence {
        basis: ManifestEvidenceBasis::ProjectFile,
        detail: format!(
            "{name} names the path of {}. The repository was not compared.",
            path_name(path)
        ),
        field: None,
        origin: Some(place.clone()),
    });
    Some(place)
}

/// Other sources in the project that lead to the same file as a controller that claims the object.
fn same_path_sources(
    project: &ProjectEvidence,
    candidates: &[ManifestOwnerCandidate],
) -> Vec<ManifestOwnerCandidate> {
    let claimed: Vec<&SourceObject> = candidates
        .iter()
        .filter_map(|candidate| candidate.controller.as_ref())
        .flat_map(|controller| definitions(controller, project))
        .collect();
    let paths: Vec<&SourcePath> = claimed
        .iter()
        .filter_map(|source| path_match(source, project))
        .map(|(path, _)| path)
        .collect();
    project
        .sources
        .iter()
        .filter(|source| !claimed.iter().any(|known| std::ptr::eq(*known, *source)))
        .filter_map(|source| {
            let (path, place) = path_match(source, project)?;
            let same = paths.iter().find(|claimed| claimed.path == path.path)?;
            let compared = match (&path.repository, &same.repository) {
                (Some(left), Some(right)) if left != right => "It uses another repository.",
                _ => "The repository was not compared.",
            };
            Some(ManifestOwnerCandidate {
                kind: if source.object.kind == "Application" {
                    ManifestOwnerKind::ArgoSource
                } else {
                    ManifestOwnerKind::FluxSource
                },
                controller: Some(source.object.clone()),
                release: None,
                source: (!has_other_repository(path, project)).then_some(place),
                evidence: vec![ManifestOwnerEvidence {
                    basis: ManifestEvidenceBasis::ProjectFile,
                    detail: format!(
                        "{} also names the path of {}. {compared}",
                        title(&source.object),
                        path_name(path)
                    ),
                    field: None,
                    origin: Some(source.origin.clone()),
                }],
            })
        })
        .collect()
}

fn helm_release(
    metadata: &ObjectMeta,
    project: &ProjectEvidence,
) -> Option<ManifestOwnerCandidate> {
    let annotations = metadata.annotations.as_ref()?;
    let name = annotations.get(HELM_NAME).filter(|name| !name.is_empty())?;
    let namespace = annotations
        .get(HELM_NAMESPACE)
        .or(metadata.namespace.as_ref());
    let release = namespace.map_or_else(|| name.clone(), |namespace| join(namespace, name));
    let mut evidence = vec![ManifestOwnerEvidence {
        basis: ManifestEvidenceBasis::LiveMetadata,
        detail: format!("Helm release {release} owns this object."),
        field: Some(format!("metadata.annotations[\"{HELM_NAME}\"]")),
        origin: None,
    }];
    let label = metadata
        .labels
        .as_ref()
        .and_then(|labels| labels.get("helm.sh/chart"));
    let source = label
        .and_then(|label| {
            project
                .charts
                .iter()
                .find(|(name, _)| names_chart(label, name))
        })
        .map(|(name, values)| {
            let place = origin(values, 1);
            evidence.push(ManifestOwnerEvidence {
                basis: ManifestEvidenceBasis::ProjectFile,
                detail: format!("The open project has a chart named {name}, as this release uses."),
                field: None,
                origin: Some(place.clone()),
            });
            place
        });
    Some(ManifestOwnerCandidate {
        kind: ManifestOwnerKind::HelmValue,
        controller: None,
        release: Some(release),
        source,
        evidence,
    })
}

/// `helm.sh/chart` is `<name>-<version>`, and a name can contain dashes.
fn names_chart(label: &str, name: &str) -> bool {
    label
        .strip_prefix(name)
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(|version| version.starts_with(|first: char| first.is_ascii_digit()))
}

/// Adds the last writer of the field to the candidate it belongs to. Another writer is a gap: it
/// can have changed the field after the source was applied.
fn field_managers(
    request: &ManifestOwnerRequest,
    metadata: &ObjectMeta,
    candidates: &mut [ManifestOwnerCandidate],
    gaps: &mut Vec<String>,
) {
    let Some(field) = request.field.as_deref() else {
        return;
    };
    let Some(steps) = parse_path(field) else {
        gaps.push("KubeCove cannot read this field path.".into());
        return;
    };
    let mut writers: Vec<_> = metadata
        .managed_fields
        .iter()
        .flatten()
        .filter(|entry| entry.subresource.as_deref().unwrap_or_default().is_empty())
        .filter(|entry| {
            entry
                .fields_v1
                .as_ref()
                .is_some_and(|fields| owns(&fields.0, &steps))
        })
        .collect();
    writers.sort_by_key(|entry| entry.time.as_ref().map(|time| time.0));
    let Some(manager) = writers.last().and_then(|entry| entry.manager.as_deref()) else {
        gaps.push("The object records no writer for this field.".into());
        return;
    };
    let expected = candidates.iter_mut().find(|candidate| match manager {
        "argocd-controller" | "argocd-application-controller" => {
            candidate.kind == ManifestOwnerKind::ArgoSource
        }
        "kustomize-controller" | "helm-controller" => {
            candidate.kind == ManifestOwnerKind::FluxSource
        }
        "helm" => candidate.kind == ManifestOwnerKind::HelmValue,
        manager if manager.starts_with("kubectl") || manager == "kubecove" => matches!(
            candidate.kind,
            ManifestOwnerKind::StandaloneManifest | ManifestOwnerKind::KustomizeOverlay
        ),
        _ => false,
    });
    match expected {
        Some(candidate) => candidate.evidence.push(ManifestOwnerEvidence {
            basis: ManifestEvidenceBasis::FieldManager,
            detail: format!("{manager} last wrote this field."),
            field: Some(field.to_owned()),
            origin: None,
        }),
        None => gaps.push(format!(
            "{manager} last wrote this field, which can differ from its source."
        )),
    }
}

fn routes(candidates: &[ManifestOwnerCandidate]) -> Vec<ManifestEditRoute> {
    let decided = match candidates {
        [only] => Some(only),
        _ => None,
    };
    let controller = candidates
        .iter()
        .find_map(|candidate| candidate.controller.as_ref());
    let route = |kind, available, reason: Option<String>| ManifestEditRoute {
        kind,
        available,
        reason,
        source: None,
        target: None,
    };
    let draft = match (decided.and_then(|only| only.source.clone()), candidates) {
        (Some(place), _) => ManifestEditRoute {
            source: Some(place),
            ..route(ManifestEditRouteKind::LocalDraft, true, None)
        },
        (None, [_, _, ..]) => route(
            ManifestEditRouteKind::LocalDraft,
            true,
            Some("The draft is kept. Choose the source before you apply it.".into()),
        ),
        (None, _) => route(
            ManifestEditRouteKind::LocalDraft,
            false,
            Some("The open project does not hold this source.".into()),
        ),
    };
    let helm = decided.and_then(|only| only.release.as_ref());
    let source = match (decided.and_then(|only| only.controller.clone()), helm) {
        (Some(controller), _) => ManifestEditRoute {
            target: Some(controller),
            ..route(ManifestEditRouteKind::OwningSource, true, None)
        },
        (None, Some(release)) => route(
            ManifestEditRouteKind::OwningSource,
            true,
            Some(format!("Helm release {release}")),
        ),
        (None, None) if candidates.len() > 1 => route(
            ManifestEditRouteKind::OwningSource,
            false,
            Some("Several sources claim this object.".into()),
        ),
        (None, None) => route(
            ManifestEditRouteKind::OwningSource,
            false,
            Some("No controller claims this object.".into()),
        ),
    };
    let live = route(
        ManifestEditRouteKind::LiveChange,
        true,
        match (controller, helm) {
            (Some(controller), _) => Some(format!(
                "{} {} can overwrite a direct change.",
                controller.kind, controller.name
            )),
            (None, Some(_)) => Some("The next Helm upgrade can overwrite a direct change.".into()),
            (None, None) => None,
        },
    );
    if controller.is_some() || helm.is_some() {
        vec![source, draft, live]
    } else {
        vec![draft, live, source]
    }
}

#[cfg(test)]
#[path = "owner_tests.rs"]
mod tests;
