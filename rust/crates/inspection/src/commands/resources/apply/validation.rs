use crate::commands::builtin_kinds::{BuiltinKind, builtin_kind};
use crate::models::AppErrorKind;
use crate::models::{AppError, YamlApplyRequest, YamlApplyTarget};
use kube::api::ApiResource;
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug)]
pub struct ValidatedApply {
    pub(crate) request: YamlApplyRequest,
    pub manifest: Value,
    pub(crate) api_resource: ApiResource,
    pub(crate) namespaced: bool,
    pub target: YamlApplyTarget,
}

pub fn validate_yaml_apply(request: YamlApplyRequest) -> Result<ValidatedApply, AppError> {
    crate::commands::helpers::validate_path_segment(&request.name, "name")?;
    crate::commands::helpers::validate_namespace(request.namespace.as_deref())?;
    let expected_api_version = request_api_version(&request)?;
    if expected_api_version == "v1"
        && (request.kind == "Secret" || request.plural.as_deref() == Some("secrets"))
    {
        return Err(AppError::new(
            "YAML apply is disabled for v1 Secrets because redacted values can corrupt data",
            AppErrorKind::Validation,
        ));
    }

    // An explicit plural must not turn a read-only built-in into an editable dynamic target.
    if expected_api_version.starts_with("autoscaling/")
        && (request.kind == "HorizontalPodAutoscaler"
            || request.plural.as_deref() == Some("horizontalpodautoscalers"))
    {
        return Err(AppError::new(
            "HorizontalPodAutoscaler is read-only",
            AppErrorKind::Validation,
        ));
    }
    if expected_api_version.starts_with("policy/")
        && (request.kind == "PodDisruptionBudget"
            || request.plural.as_deref() == Some("poddisruptionbudgets"))
    {
        return Err(AppError::new(
            "PodDisruptionBudget is read-only",
            AppErrorKind::Validation,
        ));
    }
    if expected_api_version == "v1"
        && (request.kind == "ResourceQuota" || request.plural.as_deref() == Some("resourcequotas"))
    {
        return Err(AppError::new(
            "ResourceQuota is read-only",
            AppErrorKind::Validation,
        ));
    }
    if expected_api_version == "networking.k8s.io/v1"
        && (request.kind == "NetworkPolicy" || request.plural.as_deref() == Some("networkpolicies"))
    {
        return Err(AppError::new(
            "NetworkPolicy is read-only",
            AppErrorKind::Validation,
        ));
    }

    let manifest = parse_single_document(&request.yaml)?;
    let api_version = string_field(&manifest, "apiVersion")?;
    let kind = string_field(&manifest, "kind")?;
    let metadata = manifest
        .get("metadata")
        .and_then(Value::as_object)
        .ok_or_else(|| AppError::new("metadata is required", AppErrorKind::Validation))?;
    let name = metadata
        .get("name")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| AppError::new("metadata.name is required", AppErrorKind::Validation))?;
    let manifest_namespace = metadata
        .get("namespace")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty());

    if api_version != expected_api_version {
        return Err(identity_error(
            "apiVersion",
            &expected_api_version,
            api_version,
        ));
    }
    if kind != request.kind {
        return Err(identity_error("kind", &request.kind, kind));
    }
    if name != request.name {
        return Err(identity_error("metadata.name", &request.name, name));
    }

    let (api_resource, namespaced) = api_resource_for_request(&request, api_version)?;
    crate::commands::helpers::validate_api_resource(&api_resource)?;
    if namespaced {
        let expected_namespace = request.namespace.as_deref().ok_or_else(|| {
            AppError::new(
                "metadata.namespace is required for namespaced resources",
                AppErrorKind::Validation,
            )
        })?;
        let Some(actual_namespace) = manifest_namespace else {
            return Err(AppError::new(
                "metadata.namespace is required for namespaced resources",
                AppErrorKind::Validation,
            ));
        };
        if actual_namespace != expected_namespace {
            return Err(identity_error(
                "metadata.namespace",
                expected_namespace,
                actual_namespace,
            ));
        }
    } else if let Some(actual_namespace) = manifest_namespace {
        return Err(AppError::new(
            format!(
                "cluster-scoped {} must not include metadata.namespace ({actual_namespace})",
                request.kind
            ),
            AppErrorKind::Validation,
        ));
    }

    let target = YamlApplyTarget {
        cluster_context: request.cluster_context.clone(),
        kind: request.kind.clone(),
        api_version: Some(api_version.to_string()),
        name: request.name.clone(),
        namespace: request.namespace.clone(),
    };

    Ok(ValidatedApply {
        request,
        manifest,
        api_resource,
        namespaced,
        target,
    })
}

pub(crate) fn parse_single_document(yaml: &str) -> Result<Value, AppError> {
    let mut manifest = None;
    for document in serde_yaml::Deserializer::from_str(yaml) {
        let yaml_value = serde_yaml::Value::deserialize(document)
            .map_err(|e| AppError::new(e.to_string(), AppErrorKind::Validation).with_source(e))?;
        if matches!(yaml_value, serde_yaml::Value::Null) {
            continue;
        }
        if manifest.replace(yaml_value).is_some() {
            return Err(AppError::new(
                "YAML apply accepts exactly one document",
                AppErrorKind::Validation,
            ));
        }
    }

    match manifest {
        None => Err(AppError::new(
            "YAML document is empty",
            AppErrorKind::Validation,
        )),
        Some(manifest) => serde_json::to_value(manifest)
            .map_err(|e| AppError::new(e.to_string(), AppErrorKind::Validation).with_source(e)),
    }
}

fn string_field<'a>(manifest: &'a Value, key: &str) -> Result<&'a str, AppError> {
    manifest
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| AppError::new(format!("{key} is required"), AppErrorKind::Validation))
}

pub(super) fn request_api_version(request: &YamlApplyRequest) -> Result<String, AppError> {
    if let Some(api_version) = request
        .api_version
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        return Ok(api_version.to_string());
    }
    match request
        .group
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        Some(group) => Ok(format!(
            "{group}/{}",
            request
                .version
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| AppError::new("version is required", AppErrorKind::Validation))?
        )),
        None => request
            .version
            .clone()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| builtin_apply_kind(&request.kind).map(BuiltinKind::api_version))
            .ok_or_else(|| AppError::new("apiVersion is required", AppErrorKind::Validation)),
    }
}

fn builtin_apply_kind(kind: &str) -> Option<&'static BuiltinKind> {
    builtin_kind(kind).filter(|entry| entry.apply)
}

fn api_resource_for_request(
    request: &YamlApplyRequest,
    api_version: &str,
) -> Result<(ApiResource, bool), AppError> {
    if let Some(plural) = request
        .plural
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        let namespaced = request
            .namespaced
            .ok_or_else(|| AppError::new("namespaced is required", AppErrorKind::Validation))?;
        let (group, version) = split_api_version(api_version);
        return Ok((
            ApiResource {
                group,
                version,
                api_version: api_version.to_string(),
                kind: request.kind.clone(),
                plural: plural.to_string(),
            },
            namespaced,
        ));
    }

    builtin_api_resource(&request.kind, api_version)
}

fn builtin_api_resource(kind: &str, api_version: &str) -> Result<(ApiResource, bool), AppError> {
    builtin_apply_kind(kind)
        .filter(|entry| entry.api_version() == api_version)
        .map(|entry| (entry.api_resource(), entry.namespaced))
        .ok_or_else(|| {
            AppError::new(
                format!("unsupported apply target: {api_version} {kind}"),
                AppErrorKind::Validation,
            )
        })
}

fn split_api_version(api_version: &str) -> (String, String) {
    api_version.split_once('/').map_or_else(
        || (String::new(), api_version.to_string()),
        |(group, version)| (group.to_string(), version.to_string()),
    )
}

fn identity_error(field: &str, expected: &str, actual: &str) -> AppError {
    AppError::new(
        format!("{field} must match selected resource: expected {expected}, got {actual}"),
        AppErrorKind::Validation,
    )
}

#[cfg(test)]
mod tests {
    use super::super::base_request;
    use super::*;

    #[test]
    fn rejects_multi_document_yaml() {
        let err = validate_yaml_apply(base_request(
            "apiVersion: v1\nkind: Service\nmetadata:\n  name: api\n  namespace: default\n---\napiVersion: v1\nkind: Service\nmetadata:\n  name: other\n  namespace: default\n",
        ))
        .unwrap_err();

        assert_eq!(err.kind, AppErrorKind::Validation);
        assert!(err.message.contains("exactly one document"));
    }

    #[test]
    fn rejects_identity_mismatch() {
        let err = validate_yaml_apply(base_request(
            "apiVersion: v1\nkind: Service\nmetadata:\n  name: other\n  namespace: default\n",
        ))
        .unwrap_err();

        assert_eq!(err.kind, AppErrorKind::Validation);
        assert!(err.message.contains("metadata.name"));
    }

    #[test]
    fn rejects_missing_namespace_for_namespaced_resource() {
        let err = validate_yaml_apply(base_request(
            "apiVersion: v1\nkind: Service\nmetadata:\n  name: api\n",
        ))
        .unwrap_err();

        assert_eq!(err.kind, AppErrorKind::Validation);
        assert!(err.message.contains("metadata.namespace"));
    }

    #[test]
    fn rejects_v1_secret_apply() {
        let mut request = base_request(
            "apiVersion: v1\nkind: Secret\nmetadata:\n  name: api\n  namespace: default\n",
        );
        request.kind = "Secret".to_string();
        request.name = "api".to_string();

        let err = validate_yaml_apply(request).unwrap_err();

        assert_eq!(err.kind, AppErrorKind::Validation);
        assert!(err.message.contains("Secrets"));
    }

    #[test]
    fn audit_secret_apply_rejects_inferred_api_version() {
        let mut request = base_request(
            "apiVersion: v1\nkind: Secret\nmetadata:\n  name: api\n  namespace: default\n",
        );
        request.kind = "Secret".into();
        request.api_version = Some(" ".into());
        request.version = Some("v1".into());
        assert!(validate_yaml_apply(request).is_err());
    }

    #[test]
    fn network_policy_remains_read_only_with_or_without_explicit_plural() {
        for plural in [None, Some("networkpolicies".to_owned())] {
            let mut request = base_request(
                "apiVersion: networking.k8s.io/v1\nkind: NetworkPolicy\nmetadata:\n  name: api\n  namespace: default\nspec:\n  podSelector: {}\n",
            );
            request.api_version = Some("networking.k8s.io/v1".into());
            request.kind = "NetworkPolicy".into();
            request.plural = plural;
            let error = validate_yaml_apply(request).unwrap_err();
            assert_eq!(error.kind, AppErrorKind::Validation);
            assert!(error.message.contains("NetworkPolicy"));
        }
    }

    #[test]
    fn autoscaler_cannot_be_applied_through_a_dynamic_plural() {
        for version in ["autoscaling/v2", "autoscaling/v1"] {
            let mut request = base_request(&format!(
                "apiVersion: {version}\nkind: HorizontalPodAutoscaler\nmetadata:\n  name: api\n  namespace: default\nspec: {{}}\n"
            ));
            request.kind = "HorizontalPodAutoscaler".into();
            request.api_version = Some(version.into());
            request.plural = Some("horizontalpodautoscalers".into());
            let error = validate_yaml_apply(request).unwrap_err();
            assert_eq!(error.kind, AppErrorKind::Validation);
            assert!(error.message.contains("HorizontalPodAutoscaler"));
        }
    }

    #[test]
    fn budget_and_quota_cannot_be_applied_through_a_dynamic_plural() {
        for (version, kind, plural) in [
            ("policy/v1", "PodDisruptionBudget", "poddisruptionbudgets"),
            (
                "policy/v1beta1",
                "PodDisruptionBudget",
                "poddisruptionbudgets",
            ),
            ("v1", "ResourceQuota", "resourcequotas"),
        ] {
            // The last request names another kind, so only its plural leads to the protected one.
            for (named, plural) in [
                (kind, None),
                (kind, Some(plural)),
                ("Service", Some(plural)),
            ] {
                let mut request = base_request(&format!(
                    "apiVersion: {version}\nkind: {named}\nmetadata:\n  name: api\n  namespace: default\nspec: {{}}\n"
                ));
                request.kind = named.into();
                request.api_version = Some(version.into());
                request.plural = plural.map(str::to_owned);
                let error = validate_yaml_apply(request).unwrap_err();
                assert_eq!(error.kind, AppErrorKind::Validation);
                assert_eq!(error.message, format!("{kind} is read-only"));
            }
        }
    }

    #[test]
    fn accepts_matching_selected_resource() {
        let validated = validate_yaml_apply(base_request(
            "apiVersion: v1\nkind: Service\nmetadata:\n  name: api\n  namespace: default\nspec:\n  selector:\n    app: api\n",
        ))
        .unwrap();

        assert_eq!(validated.target.kind, "Service");
        assert!(validated.namespaced);
        assert_eq!(validated.api_resource.plural, "services");
    }

    #[test]
    fn apply_target_cannot_redirect_the_resource_path() {
        let mut request = base_request(
            "apiVersion: v1\nkind: Service\nmetadata:\n  name: api\n  namespace: default\n",
        );
        request.plural = Some("secrets/token?ignored=".into());
        assert!(validate_yaml_apply(request).is_err());
    }
}
