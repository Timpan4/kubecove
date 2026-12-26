//! Rows of single kinds, kept between rebuilds of the ownership map. Any change
//! in a context rebuilds its maps, and most of the kinds a map draws are not the
//! one that changed. A kind is listed again after a change to that kind, or
//! after [`MAP_ROWS_FRESHNESS`], because the open view may not watch it.
use super::{CacheMode, ClusterLiveStore, builtin_kind, context_cache_key, normalized_namespaces};
use crate::models::{AppError, DiscoveredResourceKind, WatchResourceKind};
use std::{any::Any, future::Future, sync::Arc, time::Duration};

/// A map is served for up to 30 seconds after it was built, so its rows are at
/// most this much older than that.
const MAP_ROWS_FRESHNESS: Duration = Duration::from_secs(10);

/// An `Arc<T>` of the rows as their reader built them.
pub(super) type MapRows = Box<dyn Any + Send + Sync>;

/// The key part of a built-in kind, or of a custom kind that shares its name.
fn kind_key(api_version: &str, kind: &str) -> String {
    format!("{api_version}/{kind}")
}

fn builtin_api_version(kind: &str) -> Option<String> {
    builtin_kind(kind).map(super::super::builtin_kinds::BuiltinKind::api_version)
}

/// Whether a change to `kind` can add or remove a present custom kind: only its
/// definition and its own objects can. A custom kind can have a built-in name,
/// such as the Knative Service.
fn decides_custom_kinds(kind: &WatchResourceKind) -> bool {
    let builtin = builtin_api_version(&kind.kind).is_some_and(|builtin| {
        kind.api_version
            .as_ref()
            .is_none_or(|watched| *watched == builtin)
    });
    !builtin || kind.kind == "CustomResourceDefinition"
}

impl ClusterLiveStore {
    /// The rows of built-in `kind` in `namespaces`. One kind always has one `T`.
    pub async fn builtin_map_rows<T, F, Fut>(
        &self,
        source_key: &str,
        cluster_context: &str,
        namespaces: &[String],
        kind: &str,
        loader: F,
    ) -> Result<Arc<T>, AppError>
    where
        T: Send + Sync + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, AppError>> + Send + 'static,
    {
        let api_version = builtin_api_version(kind).unwrap_or_default();
        let kind = kind_key(&api_version, kind);
        self.map_rows(source_key, cluster_context, namespaces, &kind, loader)
            .await
    }

    /// The rows of custom `kind` in `namespaces`. Every custom kind has the same `T`.
    pub async fn custom_map_rows<T, F, Fut>(
        &self,
        source_key: &str,
        cluster_context: &str,
        namespaces: &[String],
        kind: &DiscoveredResourceKind,
        loader: F,
    ) -> Result<Arc<T>, AppError>
    where
        T: Send + Sync + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, AppError>> + Send + 'static,
    {
        let kind = kind_key(&kind.api_version, &kind.kind);
        self.map_rows(source_key, cluster_context, namespaces, &kind, loader)
            .await
    }

    async fn map_rows<T, F, Fut>(
        &self,
        source_key: &str,
        cluster_context: &str,
        namespaces: &[String],
        kind: &str,
        loader: F,
    ) -> Result<Arc<T>, AppError>
    where
        T: Send + Sync + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, AppError>> + Send + 'static,
    {
        let key = format!(
            "{}|map_kind={kind}|namespaces={}",
            context_cache_key(source_key, cluster_context),
            normalized_namespaces(namespaces)
        );
        let rows = self
            .map_rows
            .get_or_load(key, CacheMode::LiveFor(MAP_ROWS_FRESHNESS), || async {
                Ok(Box::new(Arc::new(loader().await?)) as MapRows)
            })
            .await?;
        let rows: &(dyn Any + Send + Sync) = &**rows;
        Ok(Arc::clone(
            rows.downcast_ref().expect("a kind's rows have one type"),
        ))
    }

    /// Marks what is derived from `kind` dirty after a change to it: the
    /// context's topologies, the kind's map rows, and which custom kinds are
    /// present when `kind` can change that.
    pub(super) fn mark_derived_dirty(
        &self,
        source_key: &str,
        cluster_context: &str,
        kind: &WatchResourceKind,
    ) {
        let prefix = format!("{}|", context_cache_key(source_key, cluster_context));
        let api_version = match &kind.api_version {
            Some(api_version) => Some(api_version.clone()),
            None => builtin_api_version(&kind.kind),
        };
        let rows = format!(
            "{prefix}map_kind={}",
            api_version.map_or_else(String::new, |api_version| format!(
                "{}|",
                kind_key(&api_version, &kind.kind)
            ))
        );
        self.map_rows.mark_dirty_where(|key| key.starts_with(&rows));
        self.topologies
            .mark_dirty_where(|key| key.starts_with(&prefix));
        if decides_custom_kinds(kind) {
            self.present_custom_resource_kinds
                .mark_dirty_where(|key| key.starts_with(&prefix));
        }
    }
}

#[cfg(test)]
#[path = "live_store_map_tests.rs"]
mod tests;
