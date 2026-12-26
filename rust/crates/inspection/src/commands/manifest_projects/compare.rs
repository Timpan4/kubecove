//! Offline comparison of two entries, or of two Helm values files.
use super::fields::{Exposure, diff, leaves};
use super::objects::{
    has_withheld, is_secret, is_withheld, known_part, object_ref, project_object,
    same_kind_and_name,
};
use super::project::{ProjectFiles, RenderedObject, invalid};
use super::render::{has_errors, render};
use super::structure::Structure;
use crate::models::{
    AppError, ManifestChange, ManifestCompareRequest, ManifestCompareSource, ManifestComparison,
    ManifestDiagnosticSeverity, ManifestEntryKind, ManifestEntryRef, ManifestObjectChange,
    YamlEncoding,
};
use serde_json::Value;
use std::collections::BTreeSet;

const PARTIAL: &str = "One side did not render completely, so a missing object can be an error.";
const NOT_COMPARED: &str =
    "KubeCove withholds a value of this object, so it cannot tell whether both sides are the same.";

pub(super) fn compare(
    files: &ProjectFiles,
    structure: &Structure,
    request: &ManifestCompareRequest,
) -> Result<ManifestComparison, AppError> {
    match (&request.left, &request.right) {
        (
            ManifestCompareSource::Entry { entry: left },
            ManifestCompareSource::Entry { entry: right },
        ) => entries(files, structure, left, right, request.yaml_encoding),
        (
            ManifestCompareSource::Values { path: left },
            ManifestCompareSource::Values { path: right },
        ) => values(structure, left, right),
        _ => Err(invalid("Compare two entries or two values files")),
    }
}

fn values(structure: &Structure, left: &str, right: &str) -> Result<ManifestComparison, AppError> {
    let mut diagnostics = Vec::new();
    let mut read = |path: &str| {
        let (documents, found) = structure
            .documents
            .get(path)
            .ok_or_else(|| invalid("This project has no such values file"))?;
        diagnostics.extend(found.iter().cloned());
        Ok::<Value, AppError>(documents.first().map_or_else(
            || Value::Object(serde_json::Map::new()),
            |document| document.value.clone(),
        ))
    };
    let (left, right) = (read(left)?, read(right)?);
    if has_errors(&diagnostics) {
        return Ok(ManifestComparison {
            objects: Vec::new(),
            values: Vec::new(),
            diagnostics,
            partial_reason: Some("One of the files could not be read.".to_owned()),
        });
    }
    Ok(ManifestComparison {
        objects: Vec::new(),
        values: diff(&left, &right, Exposure::Values),
        diagnostics,
        partial_reason: withheld_values(&left, &right),
    })
}

/// Names the withheld values of either file. `diff` leaves them out.
fn withheld_values(left: &Value, right: &Value) -> Option<String> {
    let paths: BTreeSet<String> = [left, right]
        .into_iter()
        .flat_map(leaves)
        .filter(|(_, text)| {
            serde_json::from_str::<Value>(text).is_ok_and(|value| is_withheld(&value))
        })
        .map(|(path, _)| path)
        .collect();
    match paths.len() {
        0 => None,
        1 => Some("1 value is withheld in these files, so it was not compared.".to_owned()),
        count => Some(format!(
            "{count} values are withheld in these files, so they were not compared."
        )),
    }
}

fn entries(
    files: &ProjectFiles,
    structure: &Structure,
    left: &ManifestEntryRef,
    right: &ManifestEntryRef,
    encoding: YamlEncoding,
) -> Result<ManifestComparison, AppError> {
    if [left, right]
        .iter()
        .any(|entry| entry.kind == ManifestEntryKind::HelmChart)
    {
        return Err(invalid("Charts are compared by their values files"));
    }
    let before = render(files, structure, left)?;
    let after = render(files, structure, right)?;
    let mut diagnostics = before.diagnostics;
    diagnostics.extend(after.diagnostics);
    diagnostics.retain(|found| found.severity == ManifestDiagnosticSeverity::Error);
    let mut objects = Vec::new();
    for (left, right) in pairs(&before.objects, &after.objects) {
        objects.extend(change(left, right, encoding)?);
    }
    objects.sort_by_key(|object| match object.change {
        ManifestChange::Changed => 0,
        ManifestChange::NotCompared => 1,
        ManifestChange::Added => 2,
        ManifestChange::Removed => 3,
        ManifestChange::Unchanged => 4,
    });
    Ok(ManifestComparison {
        objects,
        values: Vec::new(),
        partial_reason: (!diagnostics.is_empty()).then(|| PARTIAL.to_owned()),
        diagnostics,
    })
}

type Pair<'a> = (Option<&'a RenderedObject>, Option<&'a RenderedObject>);

/// Same identity first. Overlays often differ in their namespace, so what is left is matched
/// without it, but only when one object on each side fits.
fn pairs<'a>(left: &'a [RenderedObject], right: &'a [RenderedObject]) -> Vec<Pair<'a>> {
    let identity = |object: &RenderedObject| object_ref(&object.value);
    let mut rest: Vec<&RenderedObject> = right.iter().collect();
    let mut pairs: Vec<Pair<'a>> = Vec::new();
    let mut unmatched = Vec::new();
    for object in left {
        let exact = rest.iter().position(|candidate| {
            identity(object)
                .zip(identity(candidate))
                .is_some_and(|(a, b)| same_kind_and_name(&a, &b) && a.namespace == b.namespace)
        });
        match exact {
            Some(index) => pairs.push((Some(object), Some(rest.remove(index)))),
            None => unmatched.push(object),
        }
    }
    let fits = |a: &RenderedObject, b: &RenderedObject| {
        identity(a)
            .zip(identity(b))
            .is_some_and(|(a, b)| same_kind_and_name(&a, &b))
    };
    for object in unmatched.iter().copied() {
        let mut candidates = (0..rest.len()).filter(|index| fits(object, rest[*index]));
        let only = candidates.next().filter(|_| candidates.next().is_none());
        let unique = unmatched.iter().filter(|other| fits(object, other)).count() == 1;
        match only.filter(|_| unique) {
            Some(index) => pairs.push((Some(object), Some(rest.remove(index)))),
            None => pairs.push((Some(object), None)),
        }
    }
    pairs.extend(rest.into_iter().map(|object| (None, Some(object))));
    pairs
}

fn change(
    left: Option<&RenderedObject>,
    right: Option<&RenderedObject>,
    encoding: YamlEncoding,
) -> Result<Option<ManifestObjectChange>, AppError> {
    let view = |side: Option<&RenderedObject>| {
        side.map_or(Ok(None), |object| project_object(object, encoding))
    };
    let (left_view, right_view) = (view(left)?, view(right)?);
    let Some(object) = right_view
        .as_ref()
        .or(left_view.as_ref())
        .map(|view| view.object.clone())
    else {
        return Ok(None);
    };
    let (change, fields) = match (left, right) {
        (Some(left), Some(right)) => {
            let exposure = if is_secret(&left.value) || is_secret(&right.value) {
                Exposure::Secret
            } else {
                Exposure::Full
            };
            if has_withheld(&left.value) || has_withheld(&right.value) {
                let known = diff(
                    &known_part(&left.value),
                    &known_part(&right.value),
                    exposure,
                );
                return Ok(Some(ManifestObjectChange {
                    object,
                    change: ManifestChange::NotCompared,
                    left: left_view,
                    right: right_view,
                    fields: known,
                    reason: Some(NOT_COMPARED.to_owned()),
                }));
            }
            let fields = diff(&left.value, &right.value, exposure);
            if fields.is_empty() {
                (ManifestChange::Unchanged, fields)
            } else {
                (ManifestChange::Changed, fields)
            }
        }
        (None, _) => (ManifestChange::Added, Vec::new()),
        (_, None) => (ManifestChange::Removed, Vec::new()),
    };
    Ok(Some(ManifestObjectChange {
        object,
        change,
        left: left_view,
        right: right_view,
        fields,
        reason: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn object(namespace: &str, name: &str, replicas: u32) -> RenderedObject {
        RenderedObject {
            value: json!({
                "apiVersion": "apps/v1", "kind": "Deployment",
                "metadata": {"name": name, "namespace": namespace},
                "spec": {"replicas": replicas}
            }),
            origin: super::super::yaml::origin("a.yaml", 1),
        }
    }

    #[test]
    fn overlays_in_other_namespaces_are_compared_and_not_listed_as_replaced() {
        let left = [object("dev", "api", 1), object("dev", "old", 1)];
        let right = [object("prod", "api", 3), object("prod", "new", 1)];
        let pairs = pairs(&left, &right);
        assert_eq!(pairs.len(), 3);
        let changed = change(pairs[0].0, pairs[0].1, YamlEncoding::Yaml)
            .unwrap()
            .unwrap();
        assert_eq!(changed.change, ManifestChange::Changed);
        let paths: Vec<_> = changed
            .fields
            .iter()
            .map(|field| field.path.as_str())
            .collect();
        assert_eq!(paths, ["metadata.namespace", "spec.replicas"]);
    }

    fn compared(left: Value, right: Value) -> ManifestObjectChange {
        let rendered = |value| RenderedObject {
            value,
            origin: super::super::yaml::origin("a.yaml", 1),
        };
        let (left, right) = (rendered(left), rendered(right));
        change(Some(&left), Some(&right), YamlEncoding::Yaml)
            .unwrap()
            .unwrap()
    }

    fn secret(field: &str, values: Value) -> Value {
        json!({
            "apiVersion": "v1", "kind": "Secret", "metadata": {"name": "a"}, field: values
        })
    }

    #[test]
    fn a_withheld_value_is_never_reported_as_unchanged_or_as_a_difference() {
        let withheld = secret("data", json!({"token": "<redacted>"}));
        for other in [
            withheld.clone(),
            secret("data", json!({"token": "aHVudGVyMg=="})),
            secret("stringData", json!({"token": "hunter2"})),
        ] {
            for (left, right) in [(&withheld, &other), (&other, &withheld)] {
                let result = compared(left.clone(), right.clone());
                assert_eq!(result.change, ManifestChange::NotCompared);
                assert!(result.reason.is_some());
                assert_eq!(result.fields, []);
                assert!(!serde_json::to_string(&result).unwrap().contains("hunter2"));
            }
        }
        let more = secret("data", json!({"token": "<redacted>", "user": "<redacted>"}));
        let result = compared(withheld, more);
        assert_eq!(result.change, ManifestChange::NotCompared);
        assert_eq!(result.fields[0].path, "data.user");
        assert!(result.fields[0].redacted);
    }

    #[test]
    fn a_withheld_value_outside_a_secret_counts_and_known_values_are_compared() {
        let config = |value: &str| {
            json!({
                "apiVersion": "v1", "kind": "ConfigMap",
                "metadata": {"name": "a"}, "data": {"list": value}
            })
        };
        let result = compared(config("<redacted>"), config("<redacted>"));
        assert_eq!(result.change, ManifestChange::NotCompared);
        assert!(result.left.unwrap().redacted);
        let result = compared(config("a"), config("a"));
        assert_eq!(result.change, ManifestChange::Unchanged);
        assert_eq!(result.reason, None);
        let known = secret("data", json!({"token": "YQ=="}));
        assert_eq!(
            compared(known.clone(), known).change,
            ManifestChange::Unchanged
        );
    }

    #[test]
    fn two_rendered_overlays_with_different_secret_values_are_not_compared() {
        let file = |path: &str, content: String| crate::models::PlanInputFile {
            path: path.into(),
            content,
        };
        let overlay = |name: &str, token: &str| {
            [
                file(
                    &format!("{name}/kustomization.yaml"),
                    "resources: [s.yaml]\n".into(),
                ),
                file(
                    &format!("{name}/s.yaml"),
                    format!(
                        "apiVersion: v1\nkind: Secret\nmetadata: {{name: a}}\nstringData: {{token: {token}}}\n"
                    ),
                ),
            ]
        };
        let input = [overlay("dev", "one"), overlay("prod", "two")].concat();
        let files = ProjectFiles::new(input.clone()).unwrap();
        let entry = |path: &str| ManifestCompareSource::Entry {
            entry: ManifestEntryRef {
                kind: ManifestEntryKind::Kustomize,
                path: path.into(),
            },
        };
        let request = ManifestCompareRequest {
            files: input,
            left: entry("dev"),
            right: entry("prod"),
            yaml_encoding: YamlEncoding::Yaml,
        };
        let structure = super::super::structure::structure(&files);
        let result = compare(&files, &structure, &request).unwrap();
        assert_eq!(result.objects.len(), 1);
        assert_eq!(result.objects[0].change, ManifestChange::NotCompared);
    }

    #[test]
    fn withheld_helm_values_are_counted_and_not_called_equal() {
        let left = json!({"a": 1, "db": {"password": "REDACTED"}});
        let right = json!({"a": 1, "db": {"password": "hunter2"}});
        assert_eq!(diff(&left, &right, Exposure::Values).len(), 0);
        let reason = withheld_values(&left, &right).unwrap();
        assert!(reason.starts_with("1 value is withheld"), "{reason}");
        assert_eq!(withheld_values(&json!({"a": 1}), &json!({"a": 2})), None);
    }

    #[test]
    fn an_ambiguous_match_is_not_guessed() {
        let left = [object("a", "api", 1), object("b", "api", 1)];
        let right = [object("c", "api", 1)];
        assert!(
            pairs(&left, &right)
                .iter()
                .all(|(left, right)| left.is_none() || right.is_none())
        );
    }
}
