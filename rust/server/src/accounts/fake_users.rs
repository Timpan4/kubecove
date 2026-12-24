//! `users.kubecove.io` without Kubernetes, for the access tests.
use super::super::*;
use futures_util::future::BoxFuture;
use kubecove_lib::control::UserEvent;
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tokio::sync::broadcast;

/// The user's name, display name and sign-in time.
type Recorded = (String, Option<String>, Option<u64>);

pub(super) struct FakeUsers {
    pub(super) users: Mutex<HashMap<String, UserRecord>>,
    pub(super) events: broadcast::Sender<UserRecord>,
    pub(super) deletions: broadcast::Sender<(String, String)>,
    pub(super) version: AtomicU64,
    /// Reads and writes fail, as when the API server is unreachable.
    pub(super) down: AtomicBool,
    /// Changes are stored but the watch does not report them.
    pub(super) lagging: AtomicBool,
    pub(super) recorded: Mutex<Vec<Recorded>>,
}

impl FakeUsers {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            users: Mutex::default(),
            events: broadcast::channel(64).0,
            deletions: broadcast::channel(64).0,
            version: AtomicU64::new(1),
            down: AtomicBool::new(false),
            lagging: AtomicBool::new(false),
            recorded: Mutex::default(),
        })
    }

    fn next(&self) -> String {
        (self.version.fetch_add(1, Ordering::SeqCst) + 1).to_string()
    }

    pub(super) fn insert(&self, issuer: &str, subject: &str) -> UserRecord {
        let version = self.next();
        let user = UserRecord {
            name: user_object_name(issuer, subject),
            uid: format!("uid-{version}"),
            resource_version: Some(version),
            issuer: issuer.into(),
            subject: subject.into(),
            kubernetes_username: None,
            groups: Vec::new(),
            blocked: false,
            signs_in_not_before: None,
            not_before_unix: None,
            display_name: None,
            last_sign_in_time: None,
        };
        self.users
            .lock()
            .unwrap()
            .insert(user.name.clone(), user.clone());
        if !self.lagging.load(Ordering::SeqCst) {
            let _ = self.events.send(user.clone());
        }
        user
    }

    pub(super) fn edit(&self, name: &str, edit: impl FnOnce(&mut UserRecord)) {
        let version = self.next();
        let user = {
            let mut users = self.users.lock().unwrap();
            let user = users.get_mut(name).unwrap();
            edit(user);
            user.resource_version = Some(version);
            user.clone()
        };
        if !self.lagging.load(Ordering::SeqCst) {
            let _ = self.events.send(user);
        }
    }

    pub(super) fn delete(&self, name: &str) {
        self.users.lock().unwrap().remove(name).unwrap();
        let _ = self.deletions.send((name.to_owned(), self.next()));
    }

    fn check(&self) -> Result<(), AppError> {
        if self.down.load(Ordering::SeqCst) {
            Err(AppError::new("down", AppErrorKind::Network))
        } else {
            Ok(())
        }
    }
}

impl UserSource for FakeUsers {
    fn list(&self) -> BoxFuture<'_, Result<(Vec<UserRecord>, String), AppError>> {
        Box::pin(async {
            self.check()?;
            let users = self.users.lock().unwrap().values().cloned().collect();
            Ok((users, self.version.load(Ordering::SeqCst).to_string()))
        })
    }

    fn watch<'a>(
        &'a self,
        _version: String,
        on_event: &'a mut (dyn FnMut(UserEvent) + Send),
    ) -> BoxFuture<'a, Result<String, AppError>> {
        let mut events = self.events.subscribe();
        let mut deletions = self.deletions.subscribe();
        Box::pin(async move {
            self.check()?;
            on_event(UserEvent::Alive);
            loop {
                tokio::select! {
                    Ok(user) = events.recv() => on_event(UserEvent::Changed(user)),
                    Ok((name, version)) = deletions.recv() => on_event(UserEvent::Deleted {
                        name,
                        version: Some(version),
                    }),
                }
            }
        })
    }

    fn get<'a>(&'a self, name: &'a str) -> BoxFuture<'a, Result<Option<UserRecord>, AppError>> {
        Box::pin(async {
            self.check()?;
            Ok(self.users.lock().unwrap().get(name).cloned())
        })
    }

    fn create<'a>(
        &'a self,
        issuer: &'a str,
        subject: &'a str,
    ) -> BoxFuture<'a, Result<UserRecord, AppError>> {
        Box::pin(async {
            self.check()?;
            Ok(self.insert(issuer, subject))
        })
    }

    fn record_sign_in<'a>(
        &'a self,
        name: &'a str,
        display_name: Option<&'a str>,
        signed_in_unix: Option<u64>,
    ) -> BoxFuture<'a, Result<(), AppError>> {
        Box::pin(async move {
            self.recorded.lock().unwrap().push((
                name.to_owned(),
                display_name.map(str::to_owned),
                signed_in_unix,
            ));
            Ok(())
        })
    }
}
