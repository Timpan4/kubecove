//! Pod log, Argo CD Application and Helm release tools.

use super::{access_for, args};
use crate::compact::{health_state, insert_some, page};
use kubecove_gitops::commands::helm::CONSERVATIVE_SCAN_WARNING;
use kubecove_gitops::commands::{
    argocd_applications_from, helm_release_details_from, helm_release_from,
    helm_release_reconciliation_from, helm_releases_from,
};
use kubecove_live::commands::{MAX_LOG_READ_BYTES, read_pod_logs};
use kubecove_models::{
    AppError, ArgoApplicationSummary, HelmReconciliationResource, HelmReconciliationStatus,
    HelmReleaseSummary, PodLogStreamRequest,
};
use serde_json::{Map, Value, json};

pub async fn get_pod_logs(arguments: args::PodLogsArgs) -> Result<Value, AppError> {
    let (_, cluster) = access_for(arguments.context)?;
    let read = read_pod_logs(PodLogStreamRequest {
        batch_lines: false,
        cluster_context: cluster.clone(),
        kubeconfig_env_var: None,
        namespace: arguments.namespace,
        pod_name: arguments.pod,
        pod_uid: None,
        container: arguments.container,
        tail_lines: arguments.tail_lines,
        since_seconds: arguments.since_seconds,
        previous: arguments.previous,
        time_range: None,
    })
    .await?;
    let mut body = Map::new();
    body.insert("context".into(), cluster.into());
    body.insert("container".into(), read.container.into());
    body.insert("lineCount".into(), read.lines.len().into());
    body.insert("lines".into(), json!(read.lines));
    if read.truncated {
        body.insert("truncated".into(), true.into());
        body.insert(
            "truncatedReason".into(),
            format!(
                "older lines dropped or the newest line shortened to stay within \
                 {MAX_LOG_READ_BYTES} bytes"
            )
            .into(),
        );
    }
    Ok(Value::Object(body))
}

pub async fn list_argocd_applications(arguments: args::GitOpsListArgs) -> Result<Value, AppError> {
    let (access, cluster) = access_for(arguments.context)?;
    let namespace = arguments
        .namespace
        .filter(|namespace| !namespace.is_empty());
    let mut applications = argocd_applications_from(&access, &cluster, namespace.as_deref())
        .await?
        .items;
    applications
        .sort_by(|left, right| (&left.namespace, &left.name).cmp(&(&right.namespace, &right.name)));
    let mut body = page(applications, arguments.limit, arguments.offset)
        .into_json("applications", |app| application(&app));
    body.insert("context".into(), cluster.into());
    Ok(Value::Object(body))
}

fn application(app: &ArgoApplicationSummary) -> Value {
    let mut row = Map::new();
    row.insert("name".into(), app.name.clone().into());
    insert_some(&mut row, "namespace", app.namespace.clone());
    insert_some(&mut row, "project", app.project.clone());
    insert_some(&mut row, "syncStatus", app.sync_status.clone());
    insert_some(&mut row, "healthStatus", app.health_status.clone());
    row.insert(
        "health".into(),
        health_state(app.health_assessment.state).into(),
    );
    insert_some(&mut row, "operationPhase", app.operation_phase.clone());
    insert_some(
        &mut row,
        "destinationNamespace",
        app.destination_namespace.clone(),
    );
    insert_some(
        &mut row,
        "destinationServer",
        app.destination_server.clone(),
    );
    insert_some(&mut row, "sourceRepo", app.source_repo.clone());
    insert_some(&mut row, "sourceRevision", app.source_revision.clone());
    row.insert("age".into(), app.age.clone().into());
    Value::Object(row)
}

// Kubernetes error bodies can contain credentials. Keep their typed classification
// and distinguish partial storage, limited scan coverage and failed live reads.
fn helm_error(error: AppError) -> AppError {
    AppError::new("Could not read Helm release information.", error.kind)
}

fn helm_warnings(body: &mut Map<String, Value>, storage: &[String], reconciliation: &[String]) {
    let mut warnings = Vec::new();
    if !storage.is_empty() {
        warnings.push(
            "Some Helm storage could not be read. Releases or newer revisions may be missing.",
        );
    }
    if reconciliation
        .iter()
        .any(|message| message == CONSERVATIVE_SCAN_WARNING)
    {
        warnings.push(CONSERVATIVE_SCAN_WARNING);
    }
    if reconciliation
        .iter()
        .any(|message| message != CONSERVATIVE_SCAN_WARNING)
    {
        warnings
            .push("Some live resources could not be checked. Reconciliation may be incomplete.");
    }
    if !warnings.is_empty() {
        body.insert("warnings".into(), json!(warnings));
    }
}

pub async fn list_helm_releases(arguments: args::GitOpsListArgs) -> Result<Value, AppError> {
    let (access, cluster) = access_for(arguments.context)?;
    let namespace = arguments
        .namespace
        .filter(|namespace| !namespace.is_empty());
    let list = helm_releases_from(&access, &cluster, namespace.as_deref())
        .await
        .map_err(helm_error)?;
    let mut releases = list.releases;
    releases
        .sort_by(|left, right| (&left.namespace, &left.name).cmp(&(&right.namespace, &right.name)));
    let mut body = page(releases, arguments.limit, arguments.offset)
        .into_json("releases", |summary| release(&summary));
    body.insert("context".into(), cluster.into());
    helm_warnings(&mut body, &list.warnings, &[]);
    Ok(Value::Object(body))
}

fn release(release: &HelmReleaseSummary) -> Value {
    let mut row = Map::new();
    row.insert("name".into(), release.name.clone().into());
    row.insert("namespace".into(), release.namespace.clone().into());
    insert_some(&mut row, "chart", release.chart.clone());
    insert_some(&mut row, "appVersion", release.app_version.clone());
    insert_some(&mut row, "revision", release.revision);
    insert_some(&mut row, "status", release.status.clone());
    insert_some(&mut row, "updatedAt", release.updated_at.clone());
    Value::Object(row)
}

/// The latest revision's summary, value keys, manifest resources and live drift. Values
/// and manifest text never leave: they can hold credentials.
pub async fn get_helm_release(arguments: args::HelmReleaseArgs) -> Result<Value, AppError> {
    let (access, cluster) = access_for(arguments.context)?;
    // Reading only the release's namespace needs no cluster-wide storage access. The
    // storage reads use the requested namespace: a summary's namespace comes from the
    // decoded payload, which need not match where the storage object lives.
    let namespace = arguments.namespace.as_str();
    let (summary, warnings) = helm_release_from(&access, &cluster, namespace, &arguments.name)
        .await
        .map_err(helm_error)?;
    let (storage_kind, storage_name) = (&summary.storage_kind, &summary.storage_name);
    let details = helm_release_details_from(
        &access,
        &cluster,
        namespace,
        storage_kind,
        storage_name,
        None,
        None,
    )
    .await
    .map_err(helm_error)?;
    let reconciliation =
        helm_release_reconciliation_from(&access, &cluster, namespace, storage_kind, storage_name)
            .await
            .map_err(helm_error)?;
    let manifest = &details.manifest_summary;
    let totals = &reconciliation.totals;
    let mut body = Map::new();
    body.insert("context".into(), cluster.into());
    body.insert("release".into(), release(&details.summary));
    body.insert(
        "valueKeys".into(),
        json!(details.values_summary.top_level_keys),
    );
    body.insert(
        "valueCount".into(),
        details.values_summary.value_count.into(),
    );
    body.insert(
        "manifestResourceCount".into(),
        manifest.resource_count.into(),
    );
    if manifest.truncated {
        body.insert("manifestResourcesTruncated".into(), true.into());
    }
    body.insert(
        "totals".into(),
        json!({
            "tracked": totals.tracked,
            "unlabeledLive": totals.unlabeled_live,
            "missing": totals.missing,
            "labelOnly": totals.label_only,
            "unavailable": totals.unavailable,
        }),
    );
    let resources = page(
        reconciliation.resources.iter().collect(),
        arguments.limit,
        arguments.offset,
    );
    body.extend(resources.into_json("resources", drift));
    helm_warnings(&mut body, &warnings, &reconciliation.warnings);
    Ok(Value::Object(body))
}

fn drift(resource: &HelmReconciliationResource) -> Value {
    let mut row = Map::new();
    insert_some(&mut row, "kind", resource.kind.clone());
    insert_some(&mut row, "name", resource.name.clone());
    insert_some(&mut row, "namespace", resource.namespace.clone());
    let message = match resource.status {
        HelmReconciliationStatus::Tracked => "Live resource has the release label.",
        HelmReconciliationStatus::UnlabeledLive => {
            "Live resource lacks the expected release label."
        }
        HelmReconciliationStatus::Missing => "Manifest resource was not found.",
        HelmReconciliationStatus::LabelOnly => "Labeled resource is absent from the manifest.",
        HelmReconciliationStatus::Unavailable => "Could not check the manifest resource.",
    };
    row.insert("status".into(), json!(resource.status));
    row.insert("message".into(), message.into());
    if let Some(live) = &resource.live_resource {
        // Dynamic status and health reasons can be arbitrary resource text.
        let mut identity = Map::new();
        identity.insert("kind".into(), live.kind.clone().into());
        identity.insert("name".into(), live.name.clone().into());
        insert_some(&mut identity, "namespace", live.namespace.clone());
        identity.insert(
            "health".into(),
            health_state(live.health_assessment.state).into(),
        );
        row.insert("live".into(), Value::Object(identity));
    }
    Value::Object(row)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubecove_models::HealthAssessmentState;

    // Unavailable GETs and partial lists can carry server diagnostics. A successful
    // GET can carry arbitrary CRD status and health text. Keep the drift evidence.
    #[test]
    fn helm_drift_excludes_diagnostics_and_live_text() {
        let mut resource = HelmReconciliationResource {
            api_version: Some("example.test/v1".into()),
            kind: Some("Widget".into()),
            namespace: Some("shop".into()),
            name: Some("cart".into()),
            status: HelmReconciliationStatus::Unavailable,
            status_message: "API error: private-diagnostic".into(),
            in_manifest: true,
            explicit_helm_label: false,
            live_resource: None,
        };
        let row = drift(&resource);
        assert_eq!(row["status"], "unavailable");
        assert_eq!(row["name"], "cart");
        assert!(!row.to_string().contains("private-"));

        let mut live: kubecove_models::ResourceSummary = serde_json::from_value(json!({
            "cluster": "fixture", "kind": "Widget", "name": "cart", "namespace": "shop",
            "age": "1d", "status": "private-phase", "ownerRef": "private-owner"
        }))
        .unwrap();
        live.health_assessment.state = HealthAssessmentState::Degraded;
        live.health_assessment.reasons = vec!["private-condition".into()];
        resource.status = HelmReconciliationStatus::UnlabeledLive;
        resource.live_resource = Some(live);
        let row = drift(&resource);
        assert_eq!(row["status"], "unlabeledLive");
        assert_eq!(row["live"]["name"], "cart");
        assert_eq!(row["live"]["health"], "degraded");
        assert!(!row.to_string().contains("private-"));
    }
}
