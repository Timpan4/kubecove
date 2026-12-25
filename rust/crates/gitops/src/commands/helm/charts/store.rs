//! What one backend session holds: approved sources, credentials, the last index and the charts.
use super::HeldChart;
use super::failure::{Failure, invalid};
use super::http::Http;
use super::index::Index;
use super::source::Source;
use crate::commands::helm::engine::EngineSession;
use crate::models::{
    AppError, AppErrorKind, HelmChartDetails, HelmChartSource, HelmChartSourceApproval,
    HelmChartSourceKind,
};
use kubecove_kube::commands::SessionScope;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::{Semaphore, watch};
use uuid::Uuid;

const MAX_SOURCES: usize = 20;
const MAX_HELD_CHARTS: usize = 8;
const MAX_HELD_BYTES: usize = 64 * 1024 * 1024;
/// For one user action, with every redirect, sign-in and page in it.
const TIMEOUT: Duration = Duration::from_secs(60);

/// The approved sources, their credentials and the held charts of one backend session.
pub struct HelmChartStore {
    session: Mutex<Session>,
    /// One download at a time for each session.
    turn: Semaphore,
    engine: EngineSession,
    ended: watch::Sender<bool>,
    #[cfg(test)]
    fixture: super::tests::Fixture,
}

#[derive(Default)]
struct Session {
    sources: Vec<Arc<Source>>,
    /// The last index that was read, so that a fetch takes the version the user saw in it.
    index: Option<(Arc<Source>, Arc<Index>)>,
    /// The last used chart is at the end.
    charts: Vec<Arc<HeldChart>>,
}

impl Default for HelmChartStore {
    fn default() -> Self {
        Self {
            session: Mutex::default(),
            turn: Semaphore::new(1),
            engine: EngineSession::default(),
            ended: watch::Sender::new(false),
            #[cfg(test)]
            fixture: super::tests::Fixture::default(),
        }
    }
}

/// On a server a user's address must not reach the operator's network.
pub(super) fn is_server() -> bool {
    SessionScope::current_or_process().is_operator_managed()
}

fn session_ended() -> AppError {
    AppError::new("This session has ended.", AppErrorKind::Session)
}

impl HelmChartStore {
    #[cfg(test)]
    pub(super) fn with_fixture(fixture: super::tests::Fixture) -> Self {
        Self {
            fixture,
            ..Self::default()
        }
    }

    /// The chart with this digest, or `None` when the session does not hold it any more.
    pub(in crate::commands::helm) fn held(&self, digest: &str) -> Option<Arc<HeldChart>> {
        let mut session = self.lock();
        let position = session
            .charts
            .iter()
            .position(|chart| chart.details.digest == digest)?;
        let chart = session.charts.remove(position);
        session.charts.push(Arc::clone(&chart));
        Some(chart)
    }

    pub(in crate::commands::helm) fn engine(&self) -> &EngineSession {
        &self.engine
    }

    /// Ends the session and drops its credentials and charts. A download and an engine process in
    /// flight stop.
    pub fn close(&self) {
        // Before the session is emptied, so that nothing is added to it afterwards.
        self.ended.send_replace(true);
        self.engine.close();
        *self.lock() = Session::default();
    }

    pub(super) fn sources(&self) -> Result<Vec<HelmChartSource>, AppError> {
        Ok(models(&self.open()?.sources))
    }

    /// Approving the same address again replaces its name and credentials.
    pub(super) fn approve(
        &self,
        request: HelmChartSourceApproval,
    ) -> Result<HelmChartSource, AppError> {
        let mut source = Source::new(Uuid::new_v4().to_string(), request, is_server())?;
        let mut session = self.open()?;
        let same = session
            .sources
            .iter()
            .position(|known| known.kind == source.kind && known.shown_url == source.shown_url);
        if same.is_none() && session.sources.len() >= MAX_SOURCES {
            return Err(invalid(
                "A session has at most 20 chart sources. Remove one first.",
            ));
        }
        if let Some(position) = same {
            source.id.clone_from(&session.sources[position].id);
            let source = Arc::new(source);
            let model = source.model();
            session.sources[position] = source;
            return Ok(model);
        }
        let model = source.model();
        session.sources.push(Arc::new(source));
        Ok(model)
    }

    /// Charts that were fetched from it stay, because a review can refer to one.
    pub(super) fn remove(&self, id: &str) -> Result<Vec<HelmChartSource>, AppError> {
        let mut session = self.open()?;
        session.sources.retain(|source| source.id != id);
        session.index.take_if(|(source, _)| source.id == id);
        Ok(models(&session.sources))
    }

    pub(super) fn source(&self, id: &str) -> Result<Arc<Source>, AppError> {
        self.open()?
            .sources
            .iter()
            .find(|source| source.id == id)
            .map(Arc::clone)
            .ok_or_else(|| invalid("Approve this chart source first."))
    }

    pub(super) fn approved_origins(&self) -> Vec<String> {
        self.lock()
            .sources
            .iter()
            .map(|source| source.origin())
            .collect()
    }

    pub(super) fn approved_repository(&self, origin: &str) -> Option<Arc<Source>> {
        self.approved(HelmChartSourceKind::Repository, origin)
    }

    pub(super) fn approved_registry(&self, origin: &str) -> Option<Arc<Source>> {
        self.approved(HelmChartSourceKind::Registry, origin)
    }

    fn approved(&self, kind: HelmChartSourceKind, origin: &str) -> Option<Arc<Source>> {
        self.lock()
            .sources
            .iter()
            .find(|source| source.kind == kind && source.origin() == origin)
            .map(Arc::clone)
    }

    pub(super) fn known_index(&self, source: &Arc<Source>) -> Option<Arc<Index>> {
        self.lock()
            .index
            .as_ref()
            .filter(|(owner, _)| Arc::ptr_eq(owner, source))
            .map(|(_, index)| Arc::clone(index))
    }

    /// Does nothing when the source was removed or replaced in the meantime.
    pub(super) fn remember_index(&self, source: &Arc<Source>, index: Arc<Index>) {
        let mut session = self.lock();
        if session
            .sources
            .iter()
            .any(|known| Arc::ptr_eq(known, source))
        {
            session.index = Some((Arc::clone(source), index));
        }
    }

    /// Keeps the chart for a review. The least recently used ones make room for it.
    pub(super) fn hold(
        &self,
        archive: Vec<u8>,
        details: HelmChartDetails,
    ) -> Result<HelmChartDetails, AppError> {
        let mut session = self.open()?;
        session
            .charts
            .retain(|chart| chart.details.digest != details.digest);
        session.charts.push(Arc::new(HeldChart {
            archive,
            details: details.clone(),
        }));
        // One archive is far below the limit, so the new chart always stays.
        while session.charts.len() > MAX_HELD_CHARTS
            || session
                .charts
                .iter()
                .map(|chart| chart.archive.len())
                .sum::<usize>()
                > MAX_HELD_BYTES
        {
            session.charts.remove(0);
        }
        Ok(details)
    }

    #[cfg_attr(
        not(test),
        expect(clippy::unused_self, reason = "only the test build has a fixture")
    )]
    pub(super) fn http(&self) -> Http {
        Http {
            guarded: is_server(),
            last: Mutex::default(),
            #[cfg(test)]
            fixture: self.fixture.clone(),
        }
    }

    /// Runs one download with a time limit. The end of the session drops it.
    pub(super) async fn run<T>(
        &self,
        source: &str,
        download: impl Future<Output = Result<T, Failure>>,
    ) -> Result<T, AppError> {
        let mut ended = self.ended.subscribe();
        let ended = async move {
            let _ = ended.wait_for(|ended| *ended).await;
        };
        let download = tokio::time::timeout(TIMEOUT, async {
            let _turn = self.turn.acquire().await;
            download.await
        });
        tokio::select! {
            biased;
            () = ended => Err(session_ended()),
            result = download => result
                .unwrap_or(Err(Failure::TimedOut))
                .map_err(|failure| failure.error(source)),
        }
    }

    /// The session's state while it lasts. [`Self::close`] sets `ended` before it takes the lock.
    fn open(&self) -> Result<MutexGuard<'_, Session>, AppError> {
        let session = self.lock();
        if *self.ended.borrow() {
            return Err(session_ended());
        }
        Ok(session)
    }

    fn lock(&self) -> MutexGuard<'_, Session> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn models(sources: &[Arc<Source>]) -> Vec<HelmChartSource> {
    sources.iter().map(|source| source.model()).collect()
}
