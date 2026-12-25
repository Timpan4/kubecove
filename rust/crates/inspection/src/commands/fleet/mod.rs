//! What one context reports for the Fleet page (ADR 0055): versions, add-ons, workloads, Nodes,
//! certificate end dates and the API versions an upgrade changes.
//!
//! A command reads one context. A read that is denied, fails or is cut off becomes a gap beside
//! what was read, and an API server that does not answer at all is an error.

mod add_ons;
mod api_objects;
mod api_table;
mod apis;
mod certificates;
mod nodes;
mod reads;
#[cfg(test)]
mod tests;
mod workloads;
mod x509;

use crate::commands::helpers::validate_namespace;
use crate::commands::{BackendCancellationRegistry, ClusterAccess, FiniteRead, diagnostic_field};
use crate::models::{
    AppError, AppErrorKind, FleetApiReport, FleetArea, FleetContextReport, FleetCoverage,
    FleetCoverageState, FleetGap, FleetVersion,
};
use crate::runtime::State;
use chrono::{DateTime, SecondsFormat, Utc};
use kube::Client;
use reads::{Reader, gap, is_fatal};

/// Findings and certificates sent to a client. The report counts the rest.
const MAX_ROWS: usize = 500;

/// `namespaces` are read only for lists that are denied for the whole context.
/// `include_tls_secrets` lists TLS Secrets, whose keys then reach this process, so a client asks
/// the user first.
pub async fn get_fleet_context(
    cluster_context: String,
    namespaces: Vec<String>,
    include_tls_secrets: bool,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<FleetContextReport, AppError> {
    validate(&cluster_context, &namespaces)?;
    FiniteRead::new("get_fleet_context")
        .label("context", &cluster_context)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            Box::pin(async move {
                let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .read_client(&cluster_context)
                    .await?;
                let reader = Reader::new(client, cluster_context, namespaces);
                Box::pin(context_report(&reader, include_tls_secrets, Utc::now())).await
            }),
            |report| {
                vec![
                    diagnostic_field("findings", report.findings.len()),
                    diagnostic_field("gaps", report.gaps.len()),
                ]
            },
        )
        .await
}

/// Without `target_version`, the minor version after the context's own.
pub async fn get_fleet_api_compatibility(
    cluster_context: String,
    namespaces: Vec<String>,
    target_version: Option<String>,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<FleetApiReport, AppError> {
    validate(&cluster_context, &namespaces)?;
    let target = target_version
        .as_deref()
        .map(str::trim)
        .filter(|target| !target.is_empty())
        .map(target_minor)
        .transpose()?;
    FiniteRead::new("get_fleet_api_compatibility")
        .label("context", &cluster_context)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            Box::pin(async move {
                let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .read_client(&cluster_context)
                    .await?;
                let reader = Reader::new(client, cluster_context, namespaces);
                apis::report(&reader, target).await
            }),
            |report| vec![diagnostic_field("apis", report.apis.len())],
        )
        .await
}

fn validate(cluster_context: &str, namespaces: &[String]) -> Result<(), AppError> {
    if cluster_context.trim().is_empty() {
        return Err(AppError::new(
            "a fleet read requires an exact context",
            AppErrorKind::Validation,
        ));
    }
    namespaces
        .iter()
        .try_for_each(|namespace| validate_namespace(Some(namespace)))
}

fn rfc3339(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// The minor of a `1.<minor>` version, with or without `v`, patch and vendor suffix.
fn minor_of(version: &str) -> Option<u16> {
    let rest = version.strip_prefix('v').unwrap_or(version);
    let mut parts = rest
        .strip_prefix("1.")?
        .split(|c: char| !c.is_ascii_digit());
    parts.next()?.parse().ok()
}

fn target_minor(target: &str) -> Result<u16, AppError> {
    target
        .strip_prefix('v')
        .unwrap_or(target)
        .strip_prefix("1.")
        .filter(|minor| minor.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|minor| minor.parse().ok())
        .ok_or_else(|| {
            AppError::new(
                "Enter a Kubernetes minor version, such as 1.35.",
                AppErrorKind::Validation,
            )
        })
}

/// The version read, which runs first: when it gets no answer, nothing else is tried.
async fn read_version(
    client: &Client,
    cluster: &str,
) -> Result<Result<FleetVersion, FleetGap>, AppError> {
    let error = match client.apiserver_version().await {
        Ok(info) => {
            return Ok(Ok(FleetVersion {
                minor: minor_of(&info.git_version).map(|minor| format!("1.{minor}")),
                git_version: info.git_version,
            }));
        }
        Err(error) => AppError::from(error),
    };
    if is_fatal(&error) {
        return Err(error);
    }
    if matches!(error.kind, AppErrorKind::Network | AppErrorKind::Transport) {
        let message = format!("The API server of {cluster} did not answer.");
        return Err(AppError::new(message, error.kind).with_source(error));
    }
    Ok(Err(gap(
        FleetArea::Version,
        "get /version".into(),
        None,
        "",
        &error,
    )))
}

fn version_coverage(version: Option<&FleetVersion>) -> FleetCoverage {
    FleetCoverage {
        area: FleetArea::Version,
        state: version.map_or(FleetCoverageState::Unavailable, |_| {
            FleetCoverageState::Complete
        }),
        known: version.map(|_| 1),
    }
}

/// Splits a read into its value and its gap.
fn split_version(read: Result<FleetVersion, FleetGap>) -> (Option<FleetVersion>, Vec<FleetGap>) {
    match read {
        Ok(version) => (Some(version), Vec::new()),
        Err(gap) => (None, vec![gap]),
    }
}

async fn context_report(
    reader: &Reader,
    include_tls_secrets: bool,
    now: DateTime<Utc>,
) -> Result<FleetContextReport, AppError> {
    let (version, mut gaps) = split_version(read_version(&reader.client, &reader.cluster).await?);
    let (workloads, nodes, certificates) = futures_util::try_join!(
        workloads::read(reader),
        nodes::read(reader),
        certificates::read(reader, include_tls_secrets, now),
    )?;
    let mut coverage = vec![version_coverage(version.as_ref())];
    coverage.push(workloads.coverage);
    coverage.extend(nodes.coverage);
    coverage.extend(certificates.coverage);
    gaps.extend(workloads.gaps);
    gaps.extend(nodes.gaps);
    gaps.extend(certificates.gaps);

    let mut findings = certificates.findings;
    findings.extend(nodes.findings);
    findings.extend(workloads.findings);
    // Stable, so each severity keeps the order above.
    findings.sort_by_key(|finding| finding.severity);
    let mut certificates = certificates.rows;
    let findings_omitted = cut(&mut findings);
    let certificates_omitted = cut(&mut certificates);
    Ok(FleetContextReport {
        cluster: reader.cluster.clone(),
        read_at: rfc3339(now),
        version,
        workloads: workloads.counts,
        add_ons: workloads.add_ons,
        nodes: nodes.summary,
        certificates,
        findings,
        findings_omitted,
        certificates_omitted,
        coverage,
        gaps,
    })
}

/// Caps a list and returns how many rows it lost.
fn cut<T>(rows: &mut Vec<T>) -> usize {
    let omitted = rows.len().saturating_sub(MAX_ROWS);
    rows.truncate(MAX_ROWS);
    omitted
}
