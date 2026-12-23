use crate::commands::ClusterAccess;
use crate::commands::gitops_crd::{
    find_api_resource, get_crd_object, list_crd_objects_in, object_age, resource_metadata,
    resource_status, resource_yaml,
};
use crate::commands::helpers::k8s_creation_timestamp_to_rfc3339;
use crate::commands::json::at;
use crate::models::AppErrorKind;
use crate::models::{
    AppError, ArgoApplicationDetails, ArgoApplicationSourceSummary, ArgoApplicationSummary,
    VersionedList, YamlEncoding, YamlViewMode, argo_health_assessment,
};
use kube::core::DynamicObject;
use std::borrow::Cow;
use std::collections::BTreeSet;

pub(super) fn application_summary_from_object(
    cluster_context: &str,
    obj: &DynamicObject,
) -> Option<ArgoApplicationSummary> {
    let data = obj.data.as_object()?;
    let spec = data.get("spec");
    let status = data.get("status");
    let destination = spec.and_then(|spec| spec.get("destination"));
    let destination_text = |field| destination?.get(field)?.as_str();
    let destination_namespace = destination_text("namespace");
    let sources = application_sources(spec, status);
    // `status` of one of the reports in the Application's status.
    let reported = |report| status?.get(report)?.get("status")?.as_str();
    let health_status = reported("health");
    let sync_status = reported("sync");
    // The row and its delivery facts share one copy of the object's identity.
    let (delivery, identity) =
        crate::commands::delivery::list_facts::application(cluster_context, obj);

    Some(ArgoApplicationSummary {
        cluster: identity.cluster,
        name: identity.name,
        age: object_age(&obj.metadata),
        created_at: k8s_creation_timestamp_to_rfc3339(&obj.metadata.creation_timestamp),
        namespace: identity.namespace,
        project: spec
            .and_then(|spec| spec.get("project"))
            .and_then(|project| project.as_str())
            .map(String::from),
        sync_status: sync_status.map(String::from),
        operation_phase: if data.get("operation").is_some_and(|value| !value.is_null()) {
            Some("Running".into())
        } else {
            at(&obj.data, "/status/operationState/phase")
                .and_then(serde_json::Value::as_str)
                .map(|phase| phase.to_string().into())
        },
        refresh_requested: obj
            .metadata
            .annotations
            .as_ref()
            .and_then(|annotations| annotations.get("argocd.argoproj.io/refresh"))
            .cloned(),
        health_status: health_status.map(String::from),
        health_assessment: argo_health_assessment(health_status, sync_status),
        destination_server: destination_text("server").map(String::from),
        source_repo: primary_source_repo(&sources),
        source_revision: primary_source_revision(&sources),
        source_mode: application_source_mode(&sources),
        source_count: application_source_count(&sources),
        resource_version: obj.metadata.resource_version.clone(),
        uid: identity.uid,
        resource_namespaces: application_resource_namespaces(status, destination_namespace),
        tracked_resource_count: application_tracked_resource_count(status),
        destination_namespace: destination_namespace.map(String::from),
        sources,
        delivery: Some(delivery),
    })
}

#[cfg(feature = "bench-support")]
pub fn benchmark_application_summary_from_object(
    cluster_context: &str,
    obj: &DynamicObject,
) -> Option<ArgoApplicationSummary> {
    application_summary_from_object(cluster_context, obj)
}

/// List Argo CD Applications in the cluster.
pub async fn list_argocd_applications(
    cluster_context: String,
    kubeconfig_env_var: Option<String>,
) -> Result<VersionedList<ArgoApplicationSummary>, AppError> {
    let access = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?;
    argocd_applications_from(&access, &cluster_context, None).await
}

/// Applications in one namespace, or in every namespace when `namespace` is `None`.
pub async fn argocd_applications_from(
    access: &ClusterAccess,
    cluster_context: &str,
    namespace: Option<&str>,
) -> Result<VersionedList<ArgoApplicationSummary>, AppError> {
    // Validate before discovery, which returns an empty list when Argo CD is absent.
    crate::commands::helpers::validate_namespace(namespace)?;
    let client = access.read_client(cluster_context).await?;
    let ar = match find_api_resource(&client, "argoproj.io", "Application").await? {
        Some(ar) => ar,
        None => return Ok(VersionedList::default()),
    };

    list_crd_objects_in(client, &ar, namespace, |obj| {
        application_summary_from_object(cluster_context, obj)
    })
    .await
}

/// The discovered Argo CD Application resource; an error when the CRD is not installed.
pub(crate) async fn application_api_resource(
    client: &kube::Client,
) -> Result<kube::api::ApiResource, AppError> {
    find_api_resource(client, "argoproj.io", "Application")
        .await?
        .ok_or_else(|| AppError::new("Application CRD not found", AppErrorKind::Cluster))
}

/// Get detailed Argo CD Application information including YAML, metadata, and status.
pub async fn get_argocd_application_details(
    cluster_context: String,
    name: String,
    namespace: Option<String>,
    kubeconfig_env_var: Option<String>,
    yaml_view_mode: Option<YamlViewMode>,
    yaml_encoding: Option<YamlEncoding>,
) -> Result<ArgoApplicationDetails, AppError> {
    let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
        .read_client(&cluster_context)
        .await?;

    let ar = application_api_resource(&client).await?;
    let obj = get_crd_object(client.clone(), &ar, &name, namespace.as_deref()).await?;

    let yaml = resource_yaml(&obj, yaml_view_mode, yaml_encoding)?;
    let metadata = resource_metadata(&obj)?;
    let status = resource_status(&obj);
    let summary = application_summary_from_object(&cluster_context, &obj)
        .ok_or_else(|| AppError::new("invalid application data", AppErrorKind::Cluster))?;

    Ok(ArgoApplicationDetails {
        summary,
        yaml,
        metadata,
        status,
    })
}

fn application_resource_namespaces(
    status: Option<&serde_json::Value>,
    destination_namespace: Option<&str>,
) -> Vec<String> {
    let mut namespaces = BTreeSet::new();
    if let Some(resources) = application_resources(status) {
        for resource in resources {
            if let Some(namespace) = resource
                .get("namespace")
                .and_then(|namespace| namespace.as_str())
                .map(str::trim)
                .filter(|namespace| !namespace.is_empty())
            {
                namespaces.insert(namespace);
            }
        }
    }
    if namespaces.is_empty()
        && let Some(namespace) = destination_namespace
            .map(str::trim)
            .filter(|namespace| !namespace.is_empty())
    {
        namespaces.insert(namespace);
    }
    namespaces.into_iter().map(str::to_string).collect()
}

fn application_tracked_resource_count(status: Option<&serde_json::Value>) -> Option<usize> {
    application_resources(status).map(Vec::len)
}

fn application_resources(status: Option<&serde_json::Value>) -> Option<&Vec<serde_json::Value>> {
    status?.get("resources")?.as_array()
}

fn application_sources(
    spec: Option<&serde_json::Value>,
    status: Option<&serde_json::Value>,
) -> Vec<ArgoApplicationSourceSummary> {
    let Some(spec) = spec else {
        return vec![];
    };
    let sync = status.and_then(|status| status.get("sync"));

    if let Some(sources) = spec
        .get("sources")
        .and_then(|sources| sources.as_array())
        .filter(|sources| !sources.is_empty())
    {
        let resolved_revisions = sync
            .and_then(|sync| sync.get("revisions")?.as_array())
            .map_or(&[][..], Vec::as_slice);
        return sources
            .iter()
            .enumerate()
            .filter_map(|(index, source)| {
                source.as_object().map(|source| {
                    let resolved = resolved_revisions.get(index);
                    source_summary(source, resolved.and_then(|revision| revision.as_str()))
                })
            })
            .collect();
    }

    spec.get("source")
        .and_then(|source| source.as_object())
        .map_or_default(|source| {
            let resolved = sync.and_then(|sync| sync.get("revision")?.as_str());
            vec![source_summary(source, resolved)]
        })
}

fn source_summary(
    source: &serde_json::Map<String, serde_json::Value>,
    resolved_revision: Option<&str>,
) -> ArgoApplicationSourceSummary {
    let text = |field: &str| source.get(field)?.as_str().map(String::from);
    let (repo_url, path, chart) = (
        source.get("repoURL"),
        source.get("path"),
        source.get("chart"),
    );
    let owned = |value: Option<&serde_json::Value>| value?.as_str().map(String::from);
    let source_mode = if source.contains_key("plugin") {
        "plugin"
    } else if chart.is_some() || source.contains_key("helm") {
        "helm"
    } else if repo_url.is_some() || path.is_some() {
        "git"
    } else {
        "unknown"
    };

    ArgoApplicationSourceSummary {
        repo_url: owned(repo_url),
        target_revision: text("targetRevision")
            .or_else(|| (source_mode == "git").then(|| "HEAD".to_string())),
        resolved_revision: resolved_revision.map(String::from),
        path: owned(path),
        chart: owned(chart),
        source_mode: Some(source_mode.into()),
        reference: text("ref"),
    }
}

fn primary_source_repo(sources: &[ArgoApplicationSourceSummary]) -> Option<String> {
    sources.iter().find_map(|source| source.repo_url.clone())
}

fn primary_source_revision(sources: &[ArgoApplicationSourceSummary]) -> Option<String> {
    let revisions = sources
        .iter()
        .filter_map(|source| {
            source
                .target_revision
                .as_deref()
                .or(source.resolved_revision.as_deref())
        })
        .collect::<BTreeSet<_>>();
    if revisions.len() == 1 {
        return revisions.into_iter().next().map(String::from);
    }
    if revisions.len() > 1 {
        return Some(format!("{} revisions", revisions.len()));
    }
    None
}

fn application_source_mode(sources: &[ArgoApplicationSourceSummary]) -> Option<Cow<'static, str>> {
    if sources.len() > 1 {
        return Some("multi".into());
    }
    sources
        .first()
        .and_then(|source| source.source_mode.clone())
        .or_else(|| Some("unknown".into()))
}

fn application_source_count(sources: &[ArgoApplicationSourceSummary]) -> Option<usize> {
    (sources.len() > 1).then_some(sources.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kube::core::{ApiResource, DynamicObject};
    use serde_json::json;

    fn application(data: serde_json::Value) -> DynamicObject {
        DynamicObject::new(
            "checkout",
            &ApiResource {
                group: "argoproj.io".to_string(),
                version: "v1alpha1".to_string(),
                api_version: "argoproj.io/v1alpha1".to_string(),
                kind: "Application".to_string(),
                plural: "applications".to_string(),
            },
        )
        .within("argocd")
        .data(data)
    }

    #[test]
    fn exposes_external_operation_and_refresh_state() {
        let mut object = application(json!({
            "operation": { "sync": {} },
            "status": { "operationState": { "phase": "Succeeded" } }
        }));
        object.metadata.annotations = Some(std::collections::BTreeMap::from([(
            "argocd.argoproj.io/refresh".into(),
            "hard".into(),
        )]));
        let summary = application_summary_from_object("dev", &object).unwrap();
        assert_eq!(summary.operation_phase.as_deref(), Some("Running"));
        assert_eq!(summary.refresh_requested.as_deref(), Some("hard"));
        object.data.as_object_mut().unwrap().remove("operation");
        let completed = application_summary_from_object("dev", &object).unwrap();
        assert_eq!(completed.operation_phase.as_deref(), Some("Succeeded"));
    }

    #[test]
    fn rejects_non_object_application_data() {
        assert!(application_summary_from_object("kind-dev", &application(json!(null))).is_none());
    }

    #[test]
    fn extracts_unique_tracked_resource_namespaces() {
        let data = json!({
            "spec": {
                "destination": {
                    "namespace": "fallback"
                }
            },
            "status": {
                "resources": [
                    { "kind": "Deployment", "namespace": "traefik", "name": "traefik" },
                    { "kind": "Service", "namespace": "traefik", "name": "traefik" },
                    { "kind": "ConfigMap", "namespace": "monitoring", "name": "dashboard" },
                    { "kind": "ClusterRole", "name": "traefik" },
                    { "kind": "CustomResourceDefinition", "namespace": "", "name": "ignored" }
                ]
            }
        });
        let data = data.as_object().expect("application data");

        assert_eq!(
            application_resource_namespaces(data.get("status"), Some("fallback")),
            vec!["monitoring".to_string(), "traefik".to_string()]
        );
        assert_eq!(
            application_tracked_resource_count(data.get("status")),
            Some(5)
        );
    }

    #[test]
    fn falls_back_to_destination_namespace_without_status_resources() {
        let data = json!({
            "spec": {
                "destination": {
                    "namespace": "traefik"
                }
            }
        });
        let data = data.as_object().expect("application data");

        assert_eq!(
            application_resource_namespaces(data.get("status"), Some("traefik")),
            vec!["traefik".to_string()]
        );
        assert_eq!(application_tracked_resource_count(data.get("status")), None);
    }

    #[test]
    fn returns_empty_namespaces_for_all_namespace_fallback() {
        let data = json!({
            "status": {
                "resources": [
                    { "kind": "ClusterRole", "name": "traefik" }
                ]
            }
        });
        let data = data.as_object().expect("application data");

        assert_eq!(
            application_resource_namespaces(data.get("status"), None),
            Vec::<String>::new()
        );
        assert_eq!(
            application_tracked_resource_count(data.get("status")),
            Some(1)
        );
    }

    #[test]
    fn detects_application_source_modes() {
        let multi = json!({
            "spec": {
                "sources": [
                    { "repoURL": "https://git.example/apps", "path": "apps/api" },
                    { "repoURL": "https://charts.example", "chart": "redis" }
                ]
            }
        });
        let helm = json!({
            "spec": {
                "source": {
                    "repoURL": "https://charts.example",
                    "chart": "grafana"
                }
            }
        });
        let plugin = json!({
            "spec": {
                "source": {
                    "repoURL": "https://git.example/apps",
                    "plugin": { "name": "custom" }
                }
            }
        });
        let git = json!({
            "spec": {
                "source": {
                    "repoURL": "https://git.example/apps",
                    "path": "apps/api"
                }
            }
        });

        let multi = multi.as_object().expect("application data");
        let helm = helm.as_object().expect("application data");
        let plugin = plugin.as_object().expect("application data");
        let git = git.as_object().expect("application data");

        let multi_sources = application_sources(multi.get("spec"), multi.get("status"));
        let helm_sources = application_sources(helm.get("spec"), helm.get("status"));
        let plugin_sources = application_sources(plugin.get("spec"), plugin.get("status"));
        let git_sources = application_sources(git.get("spec"), git.get("status"));

        assert_eq!(
            application_source_mode(&multi_sources).as_deref(),
            Some("multi")
        );
        assert_eq!(application_source_count(&multi_sources), Some(2));
        assert_eq!(
            primary_source_repo(&multi_sources).as_deref(),
            Some("https://git.example/apps")
        );
        assert_eq!(
            primary_source_revision(&multi_sources).as_deref(),
            Some("HEAD")
        );
        assert_eq!(multi_sources[0].path.as_deref(), Some("apps/api"));
        assert_eq!(multi_sources[1].chart.as_deref(), Some("redis"));
        assert_eq!(
            application_source_mode(&helm_sources).as_deref(),
            Some("helm")
        );
        assert_eq!(
            application_source_mode(&plugin_sources).as_deref(),
            Some("plugin")
        );
        assert_eq!(
            application_source_mode(&git_sources).as_deref(),
            Some("git")
        );
    }

    #[test]
    fn leaves_out_source_fields_that_are_not_set_and_still_reads_null() {
        let source = json!({ "repoURL": "https://git.example/app", "path": "deploy" });
        let summary = source_summary(source.as_object().expect("source"), None);
        let encoded = serde_json::to_value(&summary).expect("source encodes");
        assert_eq!(
            encoded,
            json!({
                "repoUrl": "https://git.example/app",
                "targetRevision": "HEAD",
                "path": "deploy",
                "sourceMode": "git",
            })
        );

        // An older server sends every field.
        let older: ArgoApplicationSourceSummary = serde_json::from_value(json!({
            "repoUrl": "https://git.example/app", "targetRevision": null, "resolvedRevision": null,
            "path": null, "chart": null, "sourceMode": "git", "reference": null,
        }))
        .expect("older source");
        assert_eq!((older.path, older.chart), (None, None));
    }
}
