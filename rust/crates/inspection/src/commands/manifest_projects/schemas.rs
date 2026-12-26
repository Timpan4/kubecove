//! The existing kubeconform lint, once per object, with its findings placed in the source file.
use super::objects::{object_ref, redacted};
use super::project::{ProjectFiles, RenderedObject};
use super::render::without_server_fields;
use super::yaml::{diagnostic, field_line};
use crate::commands::resources::lint_kubernetes_yaml;
use crate::models::{
    AppError, KubernetesYamlLintResult, ManifestDiagnostic, ManifestDiagnosticCode,
    ManifestDiagnosticSeverity, ManifestSchemaCheck, ManifestSchemaState, PlanObjectRef,
    YamlApplyRequest, YamlEncoding,
};
use futures_util::{StreamExt, TryStreamExt, stream};

/// Each check starts one process.
const MAX_PARALLEL: usize = 4;
const MAX_CHECKED: usize = 300;
/// Both texts come from `resources/kubeconform.rs`.
const SOURCE: &str = "Kubeconform";
const UNKNOWN: &str = "Schema validation incomplete";

pub(super) async fn check(
    files: &ProjectFiles,
    objects: &[RenderedObject],
) -> Result<(ManifestSchemaCheck, Vec<ManifestDiagnostic>), AppError> {
    let mut checks = Vec::new();
    for (index, object) in objects.iter().enumerate().take(MAX_CHECKED) {
        let Some(identity) = object_ref(&object.value) else {
            continue;
        };
        let value = without_server_fields(redacted(&object.value));
        let yaml = serde_yaml::to_string(&value).map_err(|error| {
            AppError::new(
                "A rendered object could not be written as YAML",
                crate::models::AppErrorKind::Serialization,
            )
            .with_source(error)
        })?;
        checks.push((index, identity.clone(), request(&identity, yaml)));
    }
    let results: Vec<_> = stream::iter(checks)
        .map(|(index, identity, request)| async move {
            lint_kubernetes_yaml(request)
                .await
                .map(|result| (index, identity, result))
        })
        .buffered(MAX_PARALLEL)
        .try_collect()
        .await?;

    let mut diagnostics = Vec::new();
    let mut unknown = 0;
    let mut unavailable = None;
    for (index, identity, result) in results {
        let object = &objects[index];
        let KubernetesYamlLintResult {
            diagnostics: found,
            notes,
        } = result;
        for finding in found.into_iter().filter(|finding| finding.source == SOURCE) {
            let mut origin = object.origin.clone();
            if let (Some(text), Some(line), Some(field)) =
                (files.get(&origin.path), origin.line, &finding.field_path)
            {
                origin.line = Some(field_line(text, line, field));
            }
            diagnostics.push(ManifestDiagnostic {
                field_path: finding.field_path,
                object: Some(identity.clone()),
                ..diagnostic(
                    ManifestDiagnosticSeverity::Error,
                    ManifestDiagnosticCode::SchemaViolation,
                    finding.message,
                    Some(origin),
                )
            });
        }
        for note in notes {
            if note.message.starts_with(UNKNOWN) {
                unknown += 1;
                diagnostics.push(ManifestDiagnostic {
                    object: Some(identity.clone()),
                    ..diagnostic(
                        ManifestDiagnosticSeverity::Info,
                        ManifestDiagnosticCode::SchemaUnknown,
                        format!(
                            "KubeCove has no schema for {}, so its fields were not checked.",
                            identity.kind
                        ),
                        Some(object.origin.clone()),
                    )
                });
            } else {
                unavailable.get_or_insert(note.message);
            }
        }
    }
    let skipped = objects.len().saturating_sub(MAX_CHECKED);
    Ok((summary(unavailable, unknown, skipped), diagnostics))
}

fn summary(unavailable: Option<String>, unknown: usize, skipped: usize) -> ManifestSchemaCheck {
    let (state, reason) = match (unavailable, unknown, skipped) {
        (Some(reason), _, _) => (ManifestSchemaState::Unavailable, Some(reason)),
        (None, 0, 0) => (ManifestSchemaState::Checked, None),
        (None, unknown, 0) => (
            ManifestSchemaState::Partial,
            Some(match unknown {
                1 => "1 object has no known schema.".to_owned(),
                unknown => format!("{unknown} objects have no known schema."),
            }),
        ),
        (None, _, _) => (
            ManifestSchemaState::Partial,
            Some(format!(
                "Only the first {MAX_CHECKED} objects were checked."
            )),
        ),
    };
    ManifestSchemaCheck { state, reason }
}

fn request(object: &PlanObjectRef, yaml: String) -> YamlApplyRequest {
    YamlApplyRequest {
        cluster_context: String::new(),
        kubeconfig_env_var: None,
        kind: object.kind.clone(),
        api_version: Some(object.api_version.clone()),
        group: None,
        version: None,
        plural: None,
        namespaced: Some(object.namespace.is_some()),
        name: object.name.clone(),
        namespace: object.namespace.clone(),
        yaml,
        yaml_encoding: YamlEncoding::default(),
        force_conflicts: false,
        expected_uid: None,
        expected_resource_version: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Failure mode: a missing checker or schema reads as a passed check.
    #[test]
    fn only_a_full_check_counts_as_checked() {
        assert_eq!(summary(None, 0, 0).state, ManifestSchemaState::Checked);
        assert_eq!(summary(None, 1, 0).state, ManifestSchemaState::Partial);
        assert_eq!(summary(None, 0, 1).state, ManifestSchemaState::Partial);
        assert_eq!(
            summary(Some("gone".into()), 0, 0).state,
            ManifestSchemaState::Unavailable
        );
    }
}
