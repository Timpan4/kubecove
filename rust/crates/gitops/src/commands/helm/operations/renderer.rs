//! What the operations need from the engine and the chart store, so that tests can stand in for the
//! bundled binary.
use crate::commands::helm::{
    charts::{HeldChart, HelmChartStore},
    engine::{
        self, EngineSession, ManifestObject, PatchInput, RenderFailure, RenderRequest, Rendered,
        ThreeWayPatch,
    },
};
use crate::models::{AppError, AppErrorKind, HelmEngineStatus};
use futures_util::future::BoxFuture;
use kube::Client;
use std::sync::Arc;

pub(super) trait Renderer: Sync {
    fn status(&self) -> BoxFuture<'_, HelmEngineStatus>;

    fn held(&self, digest: &str) -> Option<Arc<HeldChart>>;

    fn render<'a>(
        &'a self,
        client: &'a Client,
        request: RenderRequest<'a>,
    ) -> BoxFuture<'a, Result<Rendered, RenderFailure>>;

    fn decode<'a>(
        &'a self,
        manifests: &'a [&'a str],
    ) -> BoxFuture<'a, Result<Vec<Vec<ManifestObject>>, AppError>>;

    fn three_way_patches<'a>(
        &'a self,
        objects: &'a [PatchInput<'a>],
    ) -> BoxFuture<'a, Result<Vec<Result<ThreeWayPatch, AppError>>, AppError>>;
}

/// The engine beside the app and the charts of the session.
pub(super) struct Bundled<'s> {
    pub(super) charts: Option<&'s HelmChartStore>,
}

impl Bundled<'_> {
    fn session(&self) -> Result<&EngineSession, AppError> {
        self.charts.map(HelmChartStore::engine).ok_or_else(|| {
            AppError::new(
                "The Helm engine was used outside a session.",
                AppErrorKind::Internal,
            )
        })
    }
}

impl Renderer for Bundled<'_> {
    fn status(&self) -> BoxFuture<'_, HelmEngineStatus> {
        Box::pin(engine::status())
    }

    fn held(&self, digest: &str) -> Option<Arc<HeldChart>> {
        self.charts?.held(digest)
    }

    fn render<'a>(
        &'a self,
        client: &'a Client,
        request: RenderRequest<'a>,
    ) -> BoxFuture<'a, Result<Rendered, RenderFailure>> {
        Box::pin(async move { engine::render(self.session()?, client, request).await })
    }

    fn decode<'a>(
        &'a self,
        manifests: &'a [&'a str],
    ) -> BoxFuture<'a, Result<Vec<Vec<ManifestObject>>, AppError>> {
        Box::pin(async move { engine::decode(self.session()?, manifests).await })
    }

    fn three_way_patches<'a>(
        &'a self,
        objects: &'a [PatchInput<'a>],
    ) -> BoxFuture<'a, Result<Vec<Result<ThreeWayPatch, AppError>>, AppError>> {
        Box::pin(async move { engine::three_way_patches(self.session()?, objects).await })
    }
}
