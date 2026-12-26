//! Approved chart sources and the charts a session holds (ADR 0050).
//!
//! Nothing is fetched before the user asks for it, and only from an address the user approved.
//! Every index, manifest and archive is untrusted: size, time, redirects and counts have limits.
mod address;
mod archive;
mod download;
mod failure;
mod http;
mod index;
mod registry;
mod source;
mod store;
mod version;

#[cfg(test)]
mod tests;

pub use store::HelmChartStore;

use crate::models::{
    AppError, AppErrorKind, HelmChartDetails, HelmChartFetchRequest, HelmChartFile,
    HelmChartSearchRequest, HelmChartSearchResult, HelmChartSource, HelmChartSourceApproval,
    HelmChartSourceKind, HelmChartSourceRequest, HelmChartVersion, HelmChartVersionsRequest,
};
use crate::runtime::State;
use archive::Archive;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use failure::invalid;

/// The server refuses request bodies over 2 MB, and base64 adds a third.
const MAX_FILE_ON_SERVER: usize = 1_400 * 1024;
const MAX_FILE_NAME: usize = 200;

/// A chart archive with the SHA-256 that names it.
pub(super) struct HeldChart {
    pub(super) archive: Vec<u8>,
    pub(super) details: HelmChartDetails,
}

pub fn list_helm_chart_sources(
    charts: State<'_, HelmChartStore>,
) -> Result<Vec<HelmChartSource>, AppError> {
    charts.sources()
}

/// Contacts nothing. The first search or fetch shows whether the source answers.
pub async fn approve_helm_chart_source(
    request: HelmChartSourceApproval,
    charts: State<'_, HelmChartStore>,
) -> Result<HelmChartSource, AppError> {
    charts.approve(request)
}

pub fn remove_helm_chart_source(
    request: HelmChartSourceRequest,
    charts: State<'_, HelmChartStore>,
) -> Result<Vec<HelmChartSource>, AppError> {
    charts.remove(&request.source_id)
}

pub async fn search_helm_charts(
    request: HelmChartSearchRequest,
    charts: State<'_, HelmChartStore>,
) -> Result<HelmChartSearchResult, AppError> {
    let source = charts.source(&request.source_id)?;
    if source.kind == HelmChartSourceKind::Registry {
        return Err(AppError::new(
            "A registry has no chart list. Enter the chart name.",
            AppErrorKind::UnsupportedOperation,
        ));
    }
    let index = charts
        .run(&source.name, download::index(charts.inner(), &source))
        .await?;
    Ok(index.search(&request.query))
}

pub async fn list_helm_chart_versions(
    request: HelmChartVersionsRequest,
    charts: State<'_, HelmChartStore>,
) -> Result<Vec<HelmChartVersion>, AppError> {
    let source = charts.source(&request.source_id)?;
    let chart = chart_name(&request.chart)?;
    charts
        .run(
            &source.name,
            download::versions(charts.inner(), &source, chart),
        )
        .await
}

pub async fn fetch_helm_chart(
    request: HelmChartFetchRequest,
    charts: State<'_, HelmChartStore>,
) -> Result<HelmChartDetails, AppError> {
    let source = charts.source(&request.source_id)?;
    let chart = chart_name(&request.chart)?;
    let version = request.version.trim();
    if !index::is_version(version) {
        return Err(invalid("Choose a chart version."));
    }
    let fetched = charts
        .run(
            &source.name,
            download::chart(charts.inner(), &source, chart, version),
        )
        .await?;
    // Removing the source while it downloads withdraws the approval.
    charts.source(&request.source_id)?;

    let details = inspect(
        charts.inner(),
        &fetched.archive,
        fetched.origin,
        fetched.digest_verified,
    )
    .await?;
    let named = chart.rsplit('/').next().unwrap_or(chart);
    if details.chart.name != named || !same_version(&details.chart.version, version) {
        return Err(invalid(format!(
            "{} delivered another chart than {named} {version}, so it was not used.",
            source.name
        )));
    }
    charts.hold(fetched.archive.bytes, details)
}

pub async fn load_helm_chart_file(
    request: HelmChartFile,
    charts: State<'_, HelmChartStore>,
) -> Result<HelmChartDetails, AppError> {
    let archive = picked_archive(&request, store::is_server())?;
    let archive = Archive::check(archive, None)
        .await
        .map_err(|failure| failure.error("This file"))?;
    let details = inspect(
        charts.inner(),
        &archive,
        picked_name(&request.file_name),
        false,
    )
    .await?;
    charts.hold(archive.bytes, details)
}

fn picked_archive(request: &HelmChartFile, on_server: bool) -> Result<Vec<u8>, AppError> {
    let (max_bytes, too_large) = if on_server {
        (
            MAX_FILE_ON_SERVER,
            "The server accepts chart files of at most 1.4 MB. Fetch a larger chart from a source.",
        )
    } else {
        (archive::MAX_ARCHIVE_BYTES, archive::ARCHIVE_TOO_LARGE)
    };
    // Four characters hold three bytes, so this refuses the text before it is decoded.
    if request.content.len() / 4 > max_bytes / 3 + 1 {
        return Err(invalid(too_large));
    }
    let archive = STANDARD
        .decode(&request.content)
        .map_err(|_| invalid("The chart file could not be read."))?;
    if archive.len() > max_bytes {
        return Err(invalid(too_large));
    }
    Ok(archive)
}

/// The name without its directory, because a path tells about the user's machine.
fn picked_name(file_name: &str) -> String {
    let name: String = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_FILE_NAME)
        .collect();
    if name.is_empty() {
        "Chart file".into()
    } else {
        name
    }
}

async fn inspect(
    charts: &HelmChartStore,
    archive: &Archive,
    origin: String,
    digest_verified: bool,
) -> Result<HelmChartDetails, AppError> {
    let inspection = super::engine::inspect(charts.engine(), &archive.bytes).await?;
    Ok(HelmChartDetails {
        digest: archive.digest.clone(),
        origin,
        digest_verified,
        chart: inspection.chart,
        description: inspection.description,
        kube_version: inspection.kube_version,
        deprecated: inspection.deprecated,
        default_values_yaml: inspection.default_values_yaml,
        has_schema: inspection.has_schema,
        dependencies: inspection.dependencies,
        crds: inspection.crds,
        uses_lookup: inspection.uses_lookup,
    })
}

fn chart_name(chart: &str) -> Result<&str, AppError> {
    let chart = chart.trim();
    if index::is_name(chart) {
        Ok(chart)
    } else {
        Err(invalid("Enter a chart name."))
    }
}

/// Some sources write a leading `v` that the chart itself does not have.
fn same_version(left: &str, right: &str) -> bool {
    left.trim_start_matches('v') == right.trim_start_matches('v')
}
