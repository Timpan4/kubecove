//! The order in which the change goes out. Each source comes before what uses it, and nothing
//! continues with another artifact than the selected one. Flux operations run each step.
use super::catalogue::Catalogue;
use super::inputs::artifact;
use super::links::{self, Role};
use super::{Key, joined, set, text};
use kube::api::DynamicObject;
use std::collections::{BTreeMap, BTreeSet};

const MAX_STEPS: usize = 20;

/// Where one object stands before the next step may start.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Stage {
    Suspended,
    /// A source that has not reported an artifact for its current definition.
    Fetch,
    /// A source with the artifact to continue with.
    Selected(String),
    /// Waits for these objects.
    Wait(Vec<Key>),
    /// Everything before it is ready.
    Reconcile,
    /// It applied what its source offers now.
    Applied(String),
}

pub(super) fn stage(
    catalogue: &Catalogue,
    stale: &BTreeSet<Key>,
    key: &Key,
    object: &DynamicObject,
) -> Stage {
    if set(object, "/spec/suspend") {
        return Stage::Suspended;
    }
    let links = links::of(object);
    let waiting: Vec<Key> = links
        .iter()
        .filter(|link| matches!(link.role, Role::Content | Role::Dependency))
        .map(|link| &link.target)
        .filter(|target| stale.contains(*target) || !catalogue.get(target).is_some_and(settled))
        .cloned()
        .collect();
    if !waiting.is_empty() {
        return Stage::Wait(waiting);
    }
    let changed = stale.contains(key);
    if !matches!(key.kind.as_str(), "Kustomization" | "HelmRelease") {
        return match artifact(object).filter(|_| !changed && settled(object)) {
            Some(artifact) => Stage::Selected(artifact),
            None => Stage::Fetch,
        };
    }
    let offered = links
        .iter()
        .find(|link| link.role == Role::Content)
        .and_then(|link| catalogue.get(&link.target))
        .and_then(|source| text(&source.data, "/status/artifact/revision"));
    let applied = text(&object.data, "/status/lastAppliedRevision");
    match applied {
        Some(applied) if !changed && Some(applied) == offered && settled(object) => {
            Stage::Applied(applied.to_owned())
        }
        _ => Stage::Reconcile,
    }
}

/// An OCI `HelmRepository` holds only settings, and source-controller reports nothing about it.
fn address_only(object: &DynamicObject) -> bool {
    text(&object.data, "/spec/type") == Some("oci")
}

/// Whether Flux is done with the current definition and it is ready.
fn settled(object: &DynamicObject) -> bool {
    if address_only(object) {
        return true;
    }
    let generation = object.metadata.generation.unwrap_or_default();
    let observed = object
        .data
        .pointer("/status/observedGeneration")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or_default();
    let ready = super::array(&object.data, "/status/conditions")
        .iter()
        .find(|condition| text(condition, "/type") == Some("Ready"))
        .and_then(|condition| text(condition, "/status"));
    observed >= generation && ready == Some("True")
}

pub(super) fn describe(
    catalogue: &Catalogue,
    stale: &BTreeSet<Key>,
    ranks: &BTreeMap<Key, usize>,
) -> Vec<String> {
    let mut ordered: Vec<(&Key, usize)> = ranks
        .iter()
        .map(|(key, rank)| (key, *rank))
        .filter(|(key, _)| reconciles(&key.kind) && !catalogue.get(key).is_some_and(address_only))
        .collect();
    ordered.sort_by_key(|(_, rank)| *rank);
    if ordered.is_empty() {
        return Vec::new();
    }
    let more = ordered.len().saturating_sub(MAX_STEPS);
    let mut steps: Vec<String> = ordered
        .into_iter()
        .take(MAX_STEPS)
        .filter_map(|(key, rank)| {
            let object = catalogue.get(key)?;
            let what = sentence(key, &stage(catalogue, stale, key, object));
            Some(format!("Step {rank}: {what}"))
        })
        .collect();
    if more > 0 {
        steps.push(format!("{more} more objects follow in later steps."));
    }
    steps.push(
        "Stop and preview again if a definition, the selected artifact or another input changes. KubeCove does not start the next step by itself.".into(),
    );
    steps
}

fn reconciles(kind: &str) -> bool {
    matches!(
        kind,
        "GitRepository"
            | "OCIRepository"
            | "HelmRepository"
            | "HelmChart"
            | "Bucket"
            | "Kustomization"
            | "HelmRelease"
    )
}

fn sentence(key: &Key, stage: &Stage) -> String {
    let title = key.title();
    match stage {
        Stage::Suspended => format!("{title} is suspended. Resume it, or it does nothing."),
        Stage::Fetch => format!(
            "Reconcile {title}, then wait until it reports an artifact for its current definition."
        ),
        Stage::Selected(artifact) => {
            format!("{title} offers {artifact}. Continue only with this artifact.")
        }
        Stage::Wait(waiting) => format!(
            "Wait until {} is ready with the selected artifact, then reconcile {title}.",
            joined(waiting.iter().map(Key::title))
        ),
        Stage::Reconcile => {
            format!("Reconcile {title}, then wait until it applied the selected artifact.")
        }
        Stage::Applied(revision) => format!("{title} already applied {revision}."),
    }
}
