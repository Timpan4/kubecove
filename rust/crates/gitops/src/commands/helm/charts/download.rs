//! Finds a chart in an approved source and fetches its archive.
use super::archive::{ARCHIVE_TOO_LARGE, Archive, MAX_ARCHIVE_BYTES, parse_digest};
use super::failure::Failure;
use super::http::Ask;
use super::index::Index;
use super::registry::Repository;
use super::source::{Source, is_repository_path, origin, registry_reference};
use super::store::HelmChartStore;
use crate::models::{HelmChartSourceKind, HelmChartVersion};
use reqwest::Url;
use std::sync::Arc;

pub(super) struct Fetched {
    pub(super) archive: Archive,
    /// Where it came from, without a query.
    pub(super) origin: String,
    pub(super) digest_verified: bool,
}

/// Always asks the source again, so a search shows what it has now.
pub(super) async fn index(
    charts: &HelmChartStore,
    source: &Arc<Source>,
) -> Result<Arc<Index>, Failure> {
    let index = Arc::new(Index::fetch(&charts.http(), source).await?);
    charts.remember_index(source, Arc::clone(&index));
    Ok(index)
}

pub(super) async fn versions(
    charts: &HelmChartStore,
    source: &Arc<Source>,
    chart: &str,
) -> Result<Vec<HelmChartVersion>, Failure> {
    match source.kind {
        HelmChartSourceKind::Repository => index(charts, source)
            .await?
            .versions(chart)
            .ok_or(Failure::NotFound),
        HelmChartSourceKind::Registry => {
            let http = charts.http();
            let path = registry_path(source, chart)?;
            let approved = charts.approved_origins();
            Repository::new(&http, source, &path, &approved)
                .versions()
                .await
        }
    }
}

pub(super) async fn chart(
    charts: &HelmChartStore,
    source: &Arc<Source>,
    chart: &str,
    version: &str,
) -> Result<Fetched, Failure> {
    if source.kind == HelmChartSourceKind::Registry {
        let path = registry_path(source, chart)?;
        return from_registry(charts, source, &path, version, None).await;
    }

    // The version was chosen from this index. An older one that lacks it is replaced.
    let known = charts
        .known_index(source)
        .filter(|index| index.release(chart, version).is_some());
    let index = match known {
        Some(index) => index,
        None => index(charts, source).await?,
    };
    let release = index.release(chart, version).ok_or(Failure::NotFound)?;
    let published = release.digest.as_deref().map(parse_digest).transpose()?;
    let address = release.url.as_deref().ok_or(Failure::NotFound)?;

    if address.starts_with("oci://") {
        let (base, path, tag) = registry_reference(address)?;
        let registry = charts
            .approved_registry(&origin(&base))
            .ok_or_else(|| Failure::NotApproved(format!("oci://{}", base.authority())))?;
        let tag = tag.unwrap_or_else(|| version.to_owned());
        return from_registry(charts, &registry, &path, &tag, published).await;
    }

    let mut url = source
        .base
        .join(address)
        .map_err(|_| Failure::Unreadable("The chart's address in the index is not valid."))?;
    url.set_fragment(None);
    let owner = if origin(&url) == source.origin() {
        Arc::clone(source)
    } else {
        charts
            .approved_repository(&origin(&url))
            .ok_or_else(|| Failure::NotApproved(origin(&url)))?
    };
    let shown = without_query(&url);
    let bytes = charts
        .http()
        .get(Ask {
            url,
            accept: "application/gzip, application/octet-stream, */*",
            authorization: owner.authorization.as_ref(),
            max_bytes: MAX_ARCHIVE_BYTES,
            too_large: ARCHIVE_TOO_LARGE,
        })
        .await?
        .success()?
        .body;
    let digest_verified = published.is_some();
    Ok(Fetched {
        archive: Archive::check(bytes, published).await?,
        origin: shown,
        digest_verified,
    })
}

/// `indexed` is the digest that a chart index gives. It must match too.
async fn from_registry(
    charts: &HelmChartStore,
    source: &Source,
    path: &str,
    version: &str,
    indexed: Option<String>,
) -> Result<Fetched, Failure> {
    let http = charts.http();
    let approved = charts.approved_origins();
    let (bytes, digest) = Repository::new(&http, source, path, &approved)
        .archive(version)
        .await?;
    if indexed.is_some_and(|indexed| indexed != digest) {
        return Err(Failure::DigestMismatch);
    }
    Ok(Fetched {
        archive: Archive::check(bytes, Some(digest)).await?,
        origin: format!("oci://{}/{path}", source.base.authority()),
        digest_verified: true,
    })
}

fn registry_path(source: &Source, chart: &str) -> Result<String, Failure> {
    let path = if source.prefix.is_empty() {
        chart.to_owned()
    } else {
        format!("{}/{chart}", source.prefix)
    };
    if is_repository_path(&path) {
        Ok(path)
    } else {
        Err(Failure::Unreadable(
            "A chart name in a registry has lowercase letters, digits, dots, dashes and underscores.",
        ))
    }
}

fn without_query(url: &Url) -> String {
    let mut shown = url.clone();
    shown.set_query(None);
    shown.into()
}
