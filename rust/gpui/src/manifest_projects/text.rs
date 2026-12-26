//! The words and row data of the Manifests page. `ManifestProjectsPage.svelte` uses the same.

use crate::ui::Tone;
use kubecove_lib::models::{
    ManifestChange, ManifestCompareSource, ManifestDiagnostic, ManifestDiagnosticCode,
    ManifestDiagnosticSeverity, ManifestEntryKind, ManifestEntryRef, ManifestFieldChange,
    ManifestFileRole, ManifestFileUse, ManifestLiveComparison, ManifestPart, ManifestPartState,
    ManifestProjectEntry, ManifestProjectInspection, ManifestSchemaState, PlanInputFile,
    PlanItemOrigin, PlanObjectRef,
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const OFFLINE: &str = "Offline preview. The cluster has not checked these objects.";
pub(super) const INCOMPLETE: &str = "Some objects are missing from this preview.";
pub(super) const NOT_CONNECTED: &str = "Connect to a cluster first.";
pub(super) const DRAFT: &str = "Preview the draft first.";
pub(super) const WAIT: &str = "Wait for the preview.";
pub(super) const VALUES_HIDDEN: &str = "Secret values are hidden.";

pub(super) fn place(path: &str, line: Option<u32>) -> String {
    match line {
        Some(line) => format!("{path}:{line}"),
        None => path.to_owned(),
    }
}

pub(super) fn origin(origin: &PlanItemOrigin) -> String {
    place(&origin.path, origin.line)
}

pub(super) fn object(object: &PlanObjectRef) -> String {
    match &object.namespace {
        Some(namespace) => format!("{} {namespace}/{}", object.kind, object.name),
        None => format!("{} {}", object.kind, object.name),
    }
}

/// An element ID part. The API version keeps two kinds with one name apart.
pub(super) fn object_id(object: &PlanObjectRef) -> String {
    format!(
        "{}:{}:{}:{}",
        object.api_version,
        object.kind,
        object.namespace.as_deref().unwrap_or_default(),
        object.name
    )
}

pub(super) fn count(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// The picker value of an entry. A kind has one entry per directory.
pub(super) fn entry_key(entry: &ManifestEntryRef) -> String {
    let kind = match entry.kind {
        ManifestEntryKind::Manifests => "manifests",
        ManifestEntryKind::Kustomize => "kustomize",
        ManifestEntryKind::HelmChart => "chart",
    };
    format!("{kind}:{}", entry.path)
}

pub(super) fn entry(entry: &ManifestProjectEntry) -> String {
    let path = &entry.entry.path;
    let mut title = if path.is_empty() || *path == entry.label {
        entry.label.clone()
    } else {
        format!("{} ({path})", entry.label)
    };
    if entry.used_by_entry {
        title.push_str(", used by another entry");
    }
    title
}

/// What reads a file: the label of an entry, or an object of the project.
pub(super) fn reader(item: &ManifestFileUse, entries: &[ManifestProjectEntry]) -> String {
    match item {
        ManifestFileUse::Object { object: named } => object(named),
        ManifestFileUse::Entry { entry } => {
            match entries.iter().find(|known| known.entry == *entry) {
                Some(known) => known.label.clone(),
                None if entry.path.is_empty() => "Manifests".to_owned(),
                None => entry.path.clone(),
            }
        }
    }
}

/// What the selected entry can be compared with, and the source on the left. A chart compares its
/// values files, because its templates are not rendered here.
pub(super) fn compare_options(
    inspection: &ManifestProjectInspection,
) -> Option<(ManifestCompareSource, Vec<(ManifestCompareSource, String)>)> {
    let selected = inspection.selected.as_ref()?;
    if selected.kind == ManifestEntryKind::HelmChart {
        let prefix = if selected.path.is_empty() {
            String::new()
        } else {
            format!("{}/", selected.path)
        };
        let own = ["values.yaml", "values.yml"].map(|name| format!("{prefix}{name}"));
        let values: Vec<&str> = inspection
            .files
            .iter()
            .filter(|file| file.role == ManifestFileRole::HelmValues)
            .map(|file| file.path.as_str())
            .collect();
        let left = values
            .iter()
            .find(|path| own.iter().any(|own| own == *path))?;
        let source = |path: &str| ManifestCompareSource::Values { path: path.into() };
        let others = values
            .iter()
            .filter(|path| *path != left)
            .map(|path| (source(path), (*path).to_owned()))
            .collect();
        return Some((source(left), others));
    }
    let source = |entry: &ManifestEntryRef| ManifestCompareSource::Entry {
        entry: entry.clone(),
    };
    let others = inspection
        .entries
        .iter()
        .filter(|item| item.entry != *selected && item.entry.kind != ManifestEntryKind::HelmChart)
        .map(|item| (source(&item.entry), entry(item)))
        .collect();
    Some((source(selected), others))
}

/// Why the entry has no Plan, or `None` when it can be reviewed.
pub(super) fn plan_block(inspection: &ManifestProjectInspection) -> Option<&'static str> {
    let Some(selected) = &inspection.selected else {
        return Some("This entry has no objects.");
    };
    if selected.kind == ManifestEntryKind::HelmChart {
        return Some("A chart is installed from Helm, not from here.");
    }
    if inspection
        .diagnostics
        .iter()
        .any(|item| item.severity == ManifestDiagnosticSeverity::Error)
    {
        return Some("Fix the errors before you review a plan.");
    }
    if !inspection.complete {
        return Some(INCOMPLETE);
    }
    inspection
        .objects
        .is_empty()
        .then_some("This entry has no objects.")
}

pub(super) fn severity(severity: ManifestDiagnosticSeverity) -> (Tone, &'static str) {
    match severity {
        ManifestDiagnosticSeverity::Error => (Tone::Error, "error"),
        ManifestDiagnosticSeverity::Warning => (Tone::Warning, "warning"),
        ManifestDiagnosticSeverity::Info => (Tone::Neutral, "info"),
    }
}

/// `<severity>: <message>`, the accessible name of a diagnostic.
pub(super) fn diagnostic(item: &ManifestDiagnostic) -> String {
    format!("{}: {}", severity(item.severity).1, item.message)
}

/// The code as the wire writes it, which tests read from the element ID.
pub(super) fn code(code: ManifestDiagnosticCode) -> String {
    match serde_json::to_value(code) {
        Ok(serde_json::Value::String(code)) => code,
        _ => String::new(),
    }
}

pub(super) fn schemas(inspection: &ManifestProjectInspection) -> String {
    let check = &inspection.schemas;
    let state = match check.state {
        ManifestSchemaState::NotRequested => {
            return "Schemas are not checked. Check schemas can download missing schemas.".into();
        }
        ManifestSchemaState::Checked => {
            return "Every object was checked against a known schema.".into();
        }
        ManifestSchemaState::Partial => "Schemas checked in part.",
        ManifestSchemaState::Unavailable => "Schemas not checked.",
    };
    match &check.reason {
        Some(reason) => format!("{state} {reason}"),
        None => state.to_owned(),
    }
}

pub(super) fn change(change: ManifestChange) -> (Tone, &'static str) {
    match change {
        ManifestChange::Added => (Tone::Success, "added"),
        ManifestChange::Removed => (Tone::Error, "removed"),
        ManifestChange::Changed => (Tone::Warning, "changed"),
        ManifestChange::NotCompared => (Tone::Neutral, "not compared"),
        ManifestChange::Unchanged => (Tone::Neutral, "unchanged"),
    }
}

/// The badge of a part, and the state as the wire writes it.
pub(super) fn part(state: ManifestPartState) -> (Tone, &'static str, &'static str) {
    match state {
        ManifestPartState::Available => (Tone::Success, "Available", "available"),
        ManifestPartState::NotFound => (Tone::Neutral, "Not in the cluster", "notFound"),
        ManifestPartState::Denied => (Tone::Error, "Access denied", "denied"),
        ManifestPartState::Refused => (Tone::Error, "Refused", "refused"),
        ManifestPartState::Withheld => (Tone::Neutral, "Withheld", "withheld"),
        ManifestPartState::Unavailable => (Tone::Warning, "Unavailable", "unavailable"),
    }
}

/// A field value of one part. A missing part has no fields to show, which is not the same as a
/// field that is not set.
pub(super) fn part_value<'a>(part: &ManifestPart, value: Option<&'a str>) -> &'a str {
    match (value, part.state) {
        (Some(value), _) => value,
        (None, ManifestPartState::Available) => "Not set",
        (None, _) => "Unknown",
    }
}

/// What the comparison shows. It is equality only when every part was read.
pub(super) fn verdict(result: &ManifestLiveComparison) -> String {
    let parts = [&result.local, &result.admission, &result.live];
    if parts
        .iter()
        .any(|part| part.state != ManifestPartState::Available)
    {
        return "Not every version is available, so this does not show that they match.".into();
    }
    match result.fields.len() {
        0 => "The three versions have the same fields.".into(),
        1 => "1 field differs.".into(),
        fields => format!("{fields} fields differ."),
    }
}

pub(super) fn field_change(item: &ManifestFieldChange) -> String {
    let value = |value: &Option<String>| value.clone().unwrap_or_else(|| "Not set".to_owned());
    if item.redacted {
        "Changed, value hidden".to_owned()
    } else {
        format!("{} → {}", value(&item.left), value(&item.right))
    }
}

/// A row of the project tree: a directory, or the file at `index` of the project.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum TreeRow<'a> {
    Directory { path: &'a str, depth: usize },
    File { index: usize, depth: usize },
}

/// Files below their directories. A directory comes once, before its first file.
pub(super) fn tree(files: &[PlanInputFile]) -> Vec<TreeRow<'_>> {
    let mut order: Vec<usize> = (0..files.len()).collect();
    // Segments compare one by one, so `a/b` stays with `a` and not behind `a-b`.
    order.sort_by(|a, b| files[*a].path.split('/').cmp(files[*b].path.split('/')));
    let mut rows = Vec::with_capacity(files.len());
    let mut open: Vec<&str> = Vec::new();
    for index in order {
        let path = files[index].path.as_str();
        let directories: Vec<&str> = path
            .match_indices('/')
            .map(|(end, _)| &path[..end])
            .collect();
        let shared = open
            .iter()
            .zip(&directories)
            .take_while(|(a, b)| a == b)
            .count();
        open.truncate(shared);
        for directory in &directories[shared..] {
            rows.push(TreeRow::Directory {
                path: directory,
                depth: open.len(),
            });
            open.push(directory);
        }
        rows.push(TreeRow::File {
            index,
            depth: open.len(),
        });
    }
    rows
}

fn contents(files: &[PlanInputFile]) -> BTreeMap<&str, &str> {
    files
        .iter()
        .map(|file| (file.path.as_str(), file.content.as_str()))
        .collect()
}

/// The paths that were added, removed or edited between two reads, sorted.
pub(super) fn changed_files(before: &[PlanInputFile], after: &[PlanInputFile]) -> Vec<String> {
    let (before, after) = (contents(before), contents(after));
    let paths: BTreeSet<&str> = before.keys().chain(after.keys()).copied().collect();
    paths
        .into_iter()
        .filter(|path| before.get(path) != after.get(path))
        .map(str::to_owned)
        .collect()
}

/// Names a few changed files and counts the rest.
pub(super) fn files_changed(paths: &[String]) -> String {
    const NAMED: usize = 3;
    let mut names = paths[..paths.len().min(NAMED)].join(", ");
    if paths.len() > NAMED {
        names.push_str(&format!(" and {} more", paths.len() - NAMED));
    }
    format!("The files changed since the last preview: {names}.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(path: &str, content: &str) -> PlanInputFile {
        PlanInputFile {
            path: path.into(),
            content: content.into(),
        }
    }

    #[test]
    fn edited_added_and_removed_files_are_all_changes() {
        let before = [input("a", "1"), input("b", "1"), input("c", "1")];
        let after = [input("d", "1"), input("c", "1"), input("a", "2")];
        assert_eq!(changed_files(&before, &after), ["a", "b", "d"]);
        // The order of a read says nothing about its content.
        let reordered = [input("c", "1"), input("a", "1"), input("b", "1")];
        assert!(changed_files(&before, &reordered).is_empty());
    }

    #[test]
    fn a_missing_part_is_never_equality() {
        let part = |state| ManifestPart {
            state,
            yaml: None,
            reason: None,
        };
        let comparison = |live| ManifestLiveComparison {
            cluster_context: "dev".into(),
            object: PlanObjectRef {
                api_version: "v1".into(),
                kind: "Service".into(),
                namespace: None,
                name: "api".into(),
            },
            origin: PlanItemOrigin {
                path: "api.yaml".into(),
                line: None,
            },
            local: part(ManifestPartState::Available),
            admission: part(ManifestPartState::Available),
            live: part(live),
            fields: Vec::new(),
        };
        assert_eq!(
            verdict(&comparison(ManifestPartState::Available)),
            "The three versions have the same fields."
        );
        for state in [
            ManifestPartState::NotFound,
            ManifestPartState::Denied,
            ManifestPartState::Refused,
            ManifestPartState::Withheld,
            ManifestPartState::Unavailable,
        ] {
            assert!(verdict(&comparison(state)).contains("does not show that they match"));
            assert_eq!(part_value(&part(state), None), "Unknown");
        }
    }

    #[test]
    fn a_directory_shows_once_with_all_its_files() {
        let files = ["a/b/one", "a-b/two", "a/three", "four"].map(|path| input(path, ""));
        let directory = |path, depth| TreeRow::Directory { path, depth };
        let file = |index, depth| TreeRow::File { index, depth };
        assert_eq!(
            tree(&files),
            [
                directory("a", 0),
                directory("a/b", 1),
                file(0, 2),
                file(2, 1),
                directory("a-b", 0),
                file(1, 1),
                file(3, 0),
            ]
        );
    }
}
