//! The server's live copy of `users.kubecove.io` (ADR 0056).

use crate::observe;
use futures_util::future::BoxFuture;
use kubecove_lib::{
    control::{ControlClient, UserEvent, UserRecord},
    models::AppError,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tokio::{sync::Notify, time::Instant};

/// How long a sign-in waits for the first complete list.
const SYNC_WAIT: Duration = Duration::from_secs(10);
const RETRY_MIN: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(30);

/// The control client's user operations, so tests can stand in for Kubernetes.
pub trait UserSource: Send + Sync {
    fn list(&self) -> BoxFuture<'_, Result<(Vec<UserRecord>, String), AppError>>;
    fn watch<'a>(
        &'a self,
        version: String,
        on_event: &'a mut (dyn FnMut(UserEvent) + Send),
    ) -> BoxFuture<'a, Result<String, AppError>>;
    fn get<'a>(&'a self, name: &'a str) -> BoxFuture<'a, Result<Option<UserRecord>, AppError>>;
    fn create<'a>(
        &'a self,
        issuer: &'a str,
        subject: &'a str,
    ) -> BoxFuture<'a, Result<UserRecord, AppError>>;
    fn record_sign_in<'a>(
        &'a self,
        name: &'a str,
        display_name: Option<&'a str>,
        signed_in_unix: Option<u64>,
    ) -> BoxFuture<'a, Result<(), AppError>>;
}

impl UserSource for ControlClient {
    fn list(&self) -> BoxFuture<'_, Result<(Vec<UserRecord>, String), AppError>> {
        Box::pin(self.list_users())
    }

    fn watch<'a>(
        &'a self,
        version: String,
        on_event: &'a mut (dyn FnMut(UserEvent) + Send),
    ) -> BoxFuture<'a, Result<String, AppError>> {
        Box::pin(self.watch_users(version, on_event))
    }

    fn get<'a>(&'a self, name: &'a str) -> BoxFuture<'a, Result<Option<UserRecord>, AppError>> {
        Box::pin(self.get_user(name))
    }

    fn create<'a>(
        &'a self,
        issuer: &'a str,
        subject: &'a str,
    ) -> BoxFuture<'a, Result<UserRecord, AppError>> {
        Box::pin(self.create_user(issuer, subject))
    }

    fn record_sign_in<'a>(
        &'a self,
        name: &'a str,
        display_name: Option<&'a str>,
        signed_in_unix: Option<u64>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(ControlClient::record_sign_in(
            self,
            name,
            display_name,
            signed_in_unix,
        ))
    }
}

#[derive(Default)]
struct State {
    users: HashMap<String, UserRecord>,
    /// The newest version the list or watch reported. `users` holds every object up to it.
    seen: Option<String>,
    last_contact: Option<Instant>,
    /// A self-check found that the server's own account is not safe to use.
    unsafe_account: bool,
}

impl State {
    /// Keeps the newer of the known and the given version.
    fn insert(&mut self, user: UserRecord) {
        let known = self.users.get(&user.name);
        if known.is_none_or(|known| {
            !is_older(
                user.resource_version.as_deref(),
                known.resource_version.as_deref(),
            )
        }) {
            self.users.insert(user.name.clone(), user);
        }
    }
}

pub struct UserDirectory {
    pub(super) source: Arc<dyn UserSource>,
    state: Mutex<State>,
    /// How long the last known users stay valid without an answer from Kubernetes.
    outage_limit: Duration,
    synced: Notify,
    /// Signals that some session or sign-in may have lost its access.
    pub(super) changed: Notify,
}

/// Whether `candidate` is older than `current`. Versions that are not numbers are not
/// compared, so the candidate wins.
fn is_older(candidate: Option<&str>, current: Option<&str>) -> bool {
    let number = |version: Option<&str>| version.and_then(|version| version.parse::<u128>().ok());
    matches!((number(candidate), number(current)), (Some(candidate), Some(current)) if candidate < current)
}

impl UserDirectory {
    pub fn new(source: Arc<dyn UserSource>, outage_limit: Duration) -> Self {
        Self {
            source,
            state: Mutex::default(),
            outage_limit,
            synced: Notify::new(),
            changed: Notify::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("user directory lock")
    }

    /// Whether the copy is complete, recent, and the server's own account passed its checks.
    pub fn is_usable(&self) -> bool {
        let state = self.state();
        !state.unsafe_account
            && state
                .last_contact
                .is_some_and(|contact| contact.elapsed() < self.outage_limit)
    }

    /// As if Kubernetes had not answered for longer than the limit.
    #[cfg(test)]
    pub(super) fn forget_contact_for_test(&self) {
        self.state().last_contact = Instant::now().checked_sub(self.outage_limit);
    }

    /// Waits for the first list, then reports `is_usable`.
    pub async fn ready(&self) -> bool {
        let synced = self.synced.notified();
        tokio::pin!(synced);
        synced.as_mut().enable();
        if self.state().last_contact.is_none() {
            let _ = tokio::time::timeout(SYNC_WAIT, synced).await;
        }
        self.is_usable()
    }

    pub fn set_unsafe(&self, unsafe_account: bool) {
        self.state().unsafe_account = unsafe_account;
        self.changed.notify_one();
    }

    pub fn get(&self, name: &str) -> Option<UserRecord> {
        self.state().users.get(name).cloned()
    }

    /// Reads one user directly, so a new session never relies on a lagging watch.
    pub async fn fetch(&self, name: &str) -> Result<Option<UserRecord>, AppError> {
        let before = self.get(name);
        let user = self.source.get(name).await?;
        if let Some(user) = &user {
            self.store_read(user.clone());
        } else {
            let mut state = self.state();
            // Another request may have stored a newer object during the read.
            if state.users.get(name) == before.as_ref() {
                state.users.remove(name);
            }
            drop(state);
            self.changed.notify_one();
        }
        Ok(user)
    }

    pub async fn create(&self, issuer: &str, subject: &str) -> Result<UserRecord, AppError> {
        let user = self.source.create(issuer, subject).await?;
        self.store_read(user.clone());
        Ok(user)
    }

    /// Stores a direct read, unless the watch has already reported its deletion.
    pub(super) fn store_read(&self, user: UserRecord) {
        let mut state = self.state();
        let deleted = !state.users.contains_key(&user.name)
            && is_older(user.resource_version.as_deref(), state.seen.as_deref());
        if !deleted {
            state.insert(user);
        }
        drop(state);
        self.changed.notify_one();
    }

    pub(super) fn apply(&self, event: UserEvent) {
        self.state().last_contact = Some(Instant::now());
        match event {
            UserEvent::Changed(user) => {
                self.see(user.resource_version.as_deref());
                self.state().insert(user);
                self.changed.notify_one();
            }
            UserEvent::Deleted { name, version } => {
                self.see(version.as_deref());
                let mut state = self.state();
                // A direct read may already have stored the next object with this name.
                if state.users.get(&name).is_some_and(|known| {
                    is_older(version.as_deref(), known.resource_version.as_deref())
                }) {
                    return;
                }
                state.users.remove(&name);
                drop(state);
                self.changed.notify_one();
            }
            UserEvent::Alive => {}
        }
    }

    fn see(&self, version: Option<&str>) {
        let mut state = self.state();
        if !is_older(version, state.seen.as_deref()) {
            state.seen = version.map(str::to_owned);
        }
    }

    fn replace(&self, users: Vec<UserRecord>, version: &str) {
        let mut state = self.state();
        let mut next = users
            .into_iter()
            .map(|user| (user.name.clone(), user))
            .collect::<HashMap<_, _>>();
        for (name, known) in state.users.drain() {
            if is_older(Some(version), known.resource_version.as_deref()) {
                next.insert(name, known);
            }
        }
        state.users = next;
        state.seen = Some(version.to_owned());
        state.last_contact = Some(Instant::now());
        drop(state);
        self.synced.notify_waiters();
        self.changed.notify_one();
    }

    /// Lists and watches until the server stops.
    pub async fn follow(&self) {
        let mut retry = RETRY_MIN;
        loop {
            match self.follow_once(&mut retry).await {
                Ok(never) => match never {},
                Err(error) => observe::user_directory_failed(error.kind),
            }
            // `is_usable` turns false by itself once the outage lasts too long; the periodic
            // reconcile then ends the open sessions.
            tokio::time::sleep(retry).await;
            retry = (retry * 2).min(RETRY_MAX);
        }
    }

    async fn follow_once(
        &self,
        retry: &mut Duration,
    ) -> Result<std::convert::Infallible, AppError> {
        let (users, mut version) = self.source.list().await?;
        self.replace(users, &version);
        loop {
            let started = Instant::now();
            version = self
                .source
                .watch(version, &mut |event| self.apply(event))
                .await?;
            *retry = RETRY_MIN;
            // An API server that ends every watch at once must not be asked in a tight loop.
            if started.elapsed() < RETRY_MIN {
                tokio::time::sleep(RETRY_MIN).await;
            }
        }
    }
}
