//! Renders one entry and adds the checks that hold for every renderer.
use super::kustomize::{self, Budget};
use super::objects::{group_of, object_ref, title};
use super::project::{ProjectFiles, Rendered, RenderedObject, invalid, join};
use super::structure::{Structure, looks_like_object};
use super::yaml::{diagnostic, field_line, origin};
use crate::models::{
    AppError, ManifestDiagnostic, ManifestDiagnosticCode, ManifestDiagnosticSeverity,
    ManifestEntryKind, ManifestEntryRef,
};
use serde_json::Value;
use std::collections::BTreeMap;

const MAX_OBJECTS: usize = 2000;
/// Fields the API server writes. They are left out of every apply.
const SERVER_METADATA: [&str; 6] = [
    "managedFields",
    "uid",
    "resourceVersion",
    "generation",
    "creationTimestamp",
    "selfLink",
];

/// Err only when the project has no such entry.
pub(super) fn render(
    files: &ProjectFiles,
    structure: &Structure,
    entry: &ManifestEntryRef,
) -> Result<Rendered, AppError> {
    render_within(files, structure, entry, &mut Budget::default())
}

/// Like `render`, for several entries that share one budget.
pub(super) fn render_within(
    files: &ProjectFiles,
    structure: &Structure,
    entry: &ManifestEntryRef,
    budget: &mut Budget,
) -> Result<Rendered, AppError> {
    if !structure.entries.iter().any(|known| known.entry == *entry) {
        return Err(invalid("This project has no such entry"));
    }
    let rendered = match entry.kind {
        ManifestEntryKind::Kustomize => kustomize::render(files, &entry.path, budget),
        ManifestEntryKind::Manifests => plain(structure),
        ManifestEntryKind::HelmChart => Rendered {
            objects: Vec::new(),
            diagnostics: vec![diagnostic(
                ManifestDiagnosticSeverity::Info,
                ManifestDiagnosticCode::HelmNotRendered,
                "Chart templates are not rendered here. Preview an install to see the objects.",
                Some(origin(&join(&entry.path, "Chart.yaml"), 1)),
            )],
        },
    };
    Ok(checked(files, rendered))
}

fn plain(structure: &Structure) -> Rendered {
    let mut rendered = Rendered::default();
    for path in &structure.manifests {
        let Some((documents, diagnostics)) = structure.documents.get(path) else {
            continue;
        };
        rendered.diagnostics.extend(diagnostics.iter().cloned());
        rendered.objects.extend(
            documents
                .iter()
                .filter(|document| looks_like_object(&document.value))
                .map(|document| RenderedObject {
                    value: document.value.clone(),
                    origin: origin(path, document.line),
                }),
        );
    }
    rendered
}

/// Expands lists, then reports missing and duplicate identities and fields the server owns.
fn checked(files: &ProjectFiles, rendered: Rendered) -> Rendered {
    let mut diagnostics = rendered.diagnostics;
    let mut objects: Vec<RenderedObject> = Vec::new();
    let mut seen = BTreeMap::new();
    for object in rendered.objects.into_iter().flat_map(expand) {
        let Some(identity) = object_ref(&object.value) else {
            let field = ["apiVersion", "kind"]
                .into_iter()
                .find(|field| !object.value.get(field).is_some_and(Value::is_string))
                .unwrap_or("metadata.name");
            diagnostics.push(ManifestDiagnostic {
                field_path: Some(field.to_owned()),
                ..diagnostic(
                    ManifestDiagnosticSeverity::Error,
                    ManifestDiagnosticCode::IdentityMissing,
                    format!("This object has no {field}."),
                    Some(object.origin),
                )
            });
            continue;
        };
        let key = (
            group_of(&identity.api_version).to_owned(),
            identity.kind.clone(),
            identity.namespace.clone(),
            identity.name.clone(),
        );
        if let Some(first) = seen.get(&key) {
            diagnostics.push(ManifestDiagnostic {
                object: Some(identity.clone()),
                ..diagnostic(
                    ManifestDiagnosticSeverity::Error,
                    ManifestDiagnosticCode::DuplicateIdentity,
                    format!("{} is also defined in {first}.", title(&identity)),
                    Some(object.origin.clone()),
                )
            });
        } else {
            seen.insert(key, object.origin.path.clone());
        }
        for field in server_fields(&object.value) {
            let line = files
                .get(&object.origin.path)
                .zip(object.origin.line)
                .map(|(text, line)| field_line(text, line, &field));
            let mut place = object.origin.clone();
            place.line = line.or(place.line);
            diagnostics.push(ManifestDiagnostic {
                field_path: Some(field.clone()),
                object: Some(identity.clone()),
                ..diagnostic(
                    ManifestDiagnosticSeverity::Warning,
                    ManifestDiagnosticCode::ServerOwnedField,
                    format!("The API server owns {field}, so it is not applied."),
                    Some(place),
                )
            });
        }
        if objects.len() == MAX_OBJECTS {
            diagnostics.push(diagnostic(
                ManifestDiagnosticSeverity::Error,
                ManifestDiagnosticCode::LimitExceeded,
                format!("This entry renders more than {MAX_OBJECTS} objects."),
                Some(object.origin),
            ));
            break;
        }
        objects.push(object);
    }
    diagnostics.sort_by_key(|diagnostic| diagnostic.severity);
    Rendered {
        objects,
        diagnostics,
    }
}

/// The items of a `List`, which Kubernetes tools apply one by one.
fn expand(object: RenderedObject) -> Vec<RenderedObject> {
    let is_list = object.value.get("kind").and_then(Value::as_str) == Some("List")
        && object.value.get("apiVersion").and_then(Value::as_str) == Some("v1");
    match object.value.get("items").and_then(Value::as_array) {
        Some(items) if is_list => items
            .iter()
            .map(|item| RenderedObject {
                value: item.clone(),
                origin: object.origin.clone(),
            })
            .collect(),
        _ => vec![object],
    }
}

fn server_fields(value: &Value) -> Vec<String> {
    let filled = |value: &&Value| match value {
        Value::Null => false,
        Value::Object(map) => !map.is_empty(),
        _ => true,
    };
    let mut fields = Vec::new();
    if value.get("status").as_ref().is_some_and(filled) {
        fields.push("status".to_owned());
    }
    let metadata = value.get("metadata");
    fields.extend(
        SERVER_METADATA
            .iter()
            .filter(|field| {
                metadata
                    .and_then(|metadata| metadata.get(**field))
                    .as_ref()
                    .is_some_and(filled)
            })
            .map(|field| format!("metadata.{field}")),
    );
    fields
}

/// The object as it is applied.
pub(in crate::commands) fn without_server_fields(mut value: Value) -> Value {
    if let Value::Object(root) = &mut value {
        root.remove("status");
        if let Some(Value::Object(metadata)) = root.get_mut("metadata") {
            for field in SERVER_METADATA {
                metadata.remove(field);
            }
        }
    }
    value
}

pub(in crate::commands) fn has_errors(diagnostics: &[ManifestDiagnostic]) -> bool {
    diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == ManifestDiagnosticSeverity::Error)
}

#[cfg(test)]
mod tests {
    use super::super::structure::structure;
    use super::*;
    use crate::models::PlanInputFile;

    fn plain_project(text: &str) -> Rendered {
        let files = ProjectFiles::new(vec![PlanInputFile {
            path: "a.yaml".into(),
            content: text.into(),
        }])
        .unwrap();
        let entry = ManifestEntryRef {
            kind: ManifestEntryKind::Manifests,
            path: String::new(),
        };
        render(&files, &structure(&files), &entry).unwrap()
    }

    #[test]
    fn duplicate_and_missing_identities_are_errors_at_their_own_line() {
        let rendered = plain_project(
            "apiVersion: v1\nkind: ConfigMap\nmetadata: {name: a}\n---\napiVersion: v1\nkind: ConfigMap\nmetadata: {name: a}\n---\napiVersion: v1\nkind: ConfigMap\n",
        );
        let found: Vec<_> = rendered
            .diagnostics
            .iter()
            .map(|found| {
                (
                    found.code,
                    found.origin.as_ref().and_then(|origin| origin.line),
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                (ManifestDiagnosticCode::DuplicateIdentity, Some(5)),
                (ManifestDiagnosticCode::IdentityMissing, Some(9)),
            ]
        );
        assert!(has_errors(&rendered.diagnostics));
    }

    #[test]
    fn a_list_hides_neither_its_items_nor_their_duplicates() {
        let rendered = plain_project(
            "apiVersion: v1\nkind: List\nitems:\n  - {apiVersion: v1, kind: Secret, metadata: {name: a}}\n  - {apiVersion: v1, kind: Secret, metadata: {name: a}}\n",
        );
        assert_eq!(rendered.objects.len(), 2);
        assert_eq!(
            rendered.diagnostics[0].code,
            ManifestDiagnosticCode::DuplicateIdentity
        );
    }
}
