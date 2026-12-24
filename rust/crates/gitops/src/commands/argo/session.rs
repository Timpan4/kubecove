use super::credential_store::{SESSION_SERVICE, SecureStore as SharedSecureStore, active_store};
use crate::commands::ConnectionFingerprint;
use crate::models::AppErrorKind;
use crate::models::{AppError, ArgoApplicationRef, ArgoOperationRequest};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

pub(crate) trait SecureStore: Send + Sync {
    fn read(&self, id: &str) -> Result<Option<String>, AppError>;
    fn write(&self, id: &str, value: &str) -> Result<(), AppError>;
    fn delete(&self, id: &str) -> Result<(), AppError>;
}

struct SessionCredentialStore(Arc<dyn SharedSecureStore>);

impl SecureStore for SessionCredentialStore {
    fn read(&self, id: &str) -> Result<Option<String>, AppError> {
        self.0.read(SESSION_SERVICE, id)
    }
    fn write(&self, id: &str, value: &str) -> Result<(), AppError> {
        self.0.write(SESSION_SERVICE, id, value)
    }
    fn delete(&self, id: &str) -> Result<(), AppError> {
        self.0.delete(SESSION_SERVICE, id)
    }
}

pub const SESSION_TTL: Duration = Duration::from_mins(5);

// Every tab of one user reads the same stored reviews, but each session has its
// own `SessionStore`. Without one lock, two sessions could both read a review
// before either wrote its tombstone, and both would run it.
static CONSUMING: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OperationSession {
    pub(crate) request: ArgoOperationRequest,
    pub(crate) transport: String,
    pub(crate) issued_at: u64,
    pub(crate) expires_at: u64,
    pub(crate) workspace_id: Option<String>,
    pub(crate) application: ArgoApplicationRef,
    pub(crate) connection_id: Option<String>,
    pub(crate) connection_generation: Option<String>,
    pub(crate) connection_instance_id: Option<String>,
    /// What Argo CD reported for a reviewed resource action. Execution refuses another definition.
    #[serde(default)]
    pub(crate) resource_action_definition: Option<serde_json::Value>,
    /// Never stored, so a Kubernetes review can only run in the session that made it.
    #[serde(skip)]
    pub(crate) reviewed_cluster: Option<ReviewedCluster>,
}

/// The cluster connection that a Kubernetes review read.
#[derive(Debug, Clone)]
pub(crate) struct ReviewedCluster {
    pub(crate) source_key: String,
    pub(crate) fingerprint: ConnectionFingerprint,
}

pub(crate) struct SessionStore {
    pub(crate) records: Mutex<HashMap<String, OperationSession>>,
    consumed: Mutex<std::collections::HashSet<String>>,
    secure: Arc<dyn SecureStore>,
}

impl Default for SessionStore {
    fn default() -> Self {
        Self {
            records: Mutex::new(HashMap::new()),
            consumed: Mutex::new(std::collections::HashSet::new()),
            secure: Arc::new(SessionCredentialStore(active_store())),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Consumed {
    consumed_at: u64,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn unknown() -> AppError {
    AppError::new(
        "operation session is unknown or expired",
        AppErrorKind::ArgoOperationUnavailable,
    )
}

/// A client or proxy can send a confirmation again after it lost the answer to the first one. Only
/// the first knows its result, so this one does not claim that nothing was written.
fn already_submitted() -> AppError {
    AppError::new(
        "this review was already submitted, so its result is not known here. Check the Application before you start a new review",
        AppErrorKind::Transport,
    )
}

fn changed_since_review() -> AppError {
    AppError::new(
        "operation session changed since review",
        AppErrorKind::ArgoOperationUnavailable,
    )
}

fn expired() -> AppError {
    AppError::new(
        "operation session expired",
        AppErrorKind::ArgoOperationUnavailable,
    )
}

/// Refuses a review whose time ran out while its last checks were running.
pub(crate) fn ensure_unexpired(expires_at: u64) -> Result<(), AppError> {
    if expires_at <= now() {
        return Err(expired());
    }
    Ok(())
}

fn state_error() -> AppError {
    AppError::new(
        "Argo CD operation state unavailable",
        AppErrorKind::ArgoOperationUnavailable,
    )
}

#[cfg(test)]
fn unavailable() -> AppError {
    AppError::new(
        "native credential storage unavailable",
        AppErrorKind::CredentialUnavailable,
    )
}

impl SessionStore {
    #[cfg(test)]
    pub(crate) fn with_secure(secure: Arc<dyn SecureStore>) -> Self {
        Self {
            records: Mutex::new(HashMap::new()),
            consumed: Mutex::new(std::collections::HashSet::new()),
            secure,
        }
    }
}

pub(crate) fn issue(
    store: &SessionStore,
    request: ArgoOperationRequest,
    connection_generation: Option<String>,
    connection_instance_id: Option<String>,
    resource_action_definition: Option<serde_json::Value>,
    reviewed_cluster: Option<ReviewedCluster>,
) -> Result<(String, OperationSession), AppError> {
    let issued_at = now();
    let session = OperationSession {
        application: request.application.clone(),
        connection_id: request.connection_id.clone(),
        connection_generation,
        connection_instance_id,
        resource_action_definition,
        reviewed_cluster,
        workspace_id: request.application.workspace_id.clone(),
        transport: request.transport.clone(),
        request,
        issued_at,
        expires_at: issued_at + SESSION_TTL.as_secs(),
    };
    let id = Uuid::new_v4().to_string();
    let serialized =
        serde_json::to_string(&session).map_err(|error| state_error().with_source(error))?;
    store.secure.write(&id, &serialized)?;
    store
        .records
        .lock()
        .map_err(|_| state_error())?
        .insert(id.clone(), session.clone());
    Ok((id, session))
}

#[derive(Debug)]
pub(crate) struct SessionSnapshot {
    id: String,
    pub(crate) session: OperationSession,
    fingerprint: String,
}

fn load(store: &SessionStore, id: &str) -> Result<(OperationSession, String), AppError> {
    let value = store
        .records
        .lock()
        .map_err(|_| state_error())?
        .get(id)
        .cloned()
        .map(|session| serde_json::to_string(&session).map(|value| (session, value)))
        .transpose()
        .map_err(|error| state_error().with_source(error))?;
    if let Some(value) = value {
        return Ok(value);
    }
    load_stored(store, id)
}

fn load_stored(store: &SessionStore, id: &str) -> Result<(OperationSession, String), AppError> {
    let serialized = store.secure.read(id)?.ok_or_else(unknown)?;
    if serde_json::from_str::<Consumed>(&serialized).is_ok() {
        return Err(already_submitted());
    }
    let session =
        serde_json::from_str(&serialized).map_err(|error| unknown().with_source(error))?;
    Ok((session, serialized))
}

pub(crate) fn peek(
    store: &SessionStore,
    id: &str,
    now_override: Option<u64>,
) -> Result<SessionSnapshot, AppError> {
    if store
        .consumed
        .lock()
        .map_err(|_| state_error())?
        .contains(id)
    {
        return Err(already_submitted());
    }
    let (session, fingerprint) = load(store, id)?;
    if session.expires_at <= now_override.unwrap_or_else(now) {
        store.records.lock().map_err(|_| state_error())?.remove(id);
        store.secure.delete(id)?;
        return Err(expired());
    }
    Ok(SessionSnapshot {
        id: id.into(),
        session,
        fingerprint,
    })
}

pub(crate) fn consume(
    store: &SessionStore,
    expected: SessionSnapshot,
) -> Result<OperationSession, AppError> {
    let _consuming = CONSUMING.lock().unwrap_or_else(PoisonError::into_inner);
    let id = expected.id.as_str();
    let mut records = store.records.lock().map_err(|_| state_error())?;
    let mut consumed = store.consumed.lock().map_err(|_| state_error())?;
    if consumed.contains(id) {
        return Err(already_submitted());
    }
    let (record, fingerprint) = if let Some(record) = records.get(id).cloned() {
        let fingerprint =
            serde_json::to_string(&record).map_err(|error| state_error().with_source(error))?;
        if store
            .secure
            .read(id)?
            .is_some_and(|value| value != fingerprint)
        {
            return Err(changed_since_review());
        }
        (record, fingerprint)
    } else {
        load_stored(store, id)?
    };
    if fingerprint != expected.fingerprint {
        return Err(changed_since_review());
    }
    let consumed_at = now();
    if record.expires_at <= consumed_at {
        records.remove(id);
        store.secure.delete(id)?;
        return Err(expired());
    }
    records.remove(id);
    consumed.insert(id.to_owned());
    let tombstone = serde_json::to_string(&Consumed { consumed_at })
        .map_err(|error| state_error().with_source(error))?;
    if let Err(error) = store.secure.write(id, &tombstone) {
        let _ = store.secure.delete(id);
        return Err(error);
    }
    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    struct Memory {
        values: Mutex<HashMap<String, String>>,
        fail_write: Mutex<bool>,
        fail_delete: Mutex<bool>,
    }
    impl SecureStore for Memory {
        fn read(&self, id: &str) -> Result<Option<String>, AppError> {
            Ok(self.values.lock().unwrap().get(id).cloned())
        }
        fn write(&self, id: &str, value: &str) -> Result<(), AppError> {
            if *self.fail_write.lock().unwrap() {
                return Err(unavailable());
            }
            self.values.lock().unwrap().insert(id.into(), value.into());
            Ok(())
        }
        fn delete(&self, _id: &str) -> Result<(), AppError> {
            if *self.fail_delete.lock().unwrap() {
                Err(unavailable())
            } else {
                Ok(())
            }
        }
    }

    /// Holds each write long enough for a competing session to read first.
    #[derive(Default)]
    struct SlowWrites(Memory);

    impl SecureStore for SlowWrites {
        fn read(&self, id: &str) -> Result<Option<String>, AppError> {
            self.0.read(id)
        }
        fn write(&self, id: &str, value: &str) -> Result<(), AppError> {
            std::thread::sleep(Duration::from_millis(100));
            self.0.write(id, value)
        }
        fn delete(&self, id: &str) -> Result<(), AppError> {
            self.0.delete(id)
        }
    }

    fn session() -> OperationSession {
        let request = ArgoOperationRequest {
            transport: "kubernetes".into(),
            ..Default::default()
        };
        OperationSession {
            application: request.application.clone(),
            connection_id: None,
            connection_generation: None,
            connection_instance_id: None,
            resource_action_definition: None,
            reviewed_cluster: None,
            workspace_id: None,
            transport: request.transport.clone(),
            request,
            issued_at: 10,
            expires_at: 310,
        }
    }

    #[test]
    fn record_contains_no_credentials_and_expires_in_five_minutes() {
        let value = serde_json::to_value(session()).unwrap();
        assert_eq!(value["expiresAt"], 310);
        assert!(!serde_json::to_string(&value).unwrap().contains("token"));
    }

    #[test]
    fn legacy_kubernetes_session_without_connection_instance_id_remains_readable() {
        let memory = Arc::new(Memory::default());
        let store = SessionStore::with_secure(memory.clone());
        let mut legacy = serde_json::to_value(session()).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("connectionInstanceId");
        let serialized = serde_json::to_string(&legacy).unwrap();
        memory
            .values
            .lock()
            .unwrap()
            .insert("legacy".into(), serialized);

        let snapshot = peek(&store, "legacy", Some(10)).unwrap();
        assert_eq!(snapshot.session.transport, "kubernetes");
        assert_eq!(snapshot.session.connection_instance_id, None);
    }

    #[test]
    fn the_reviewed_cluster_stays_in_memory() {
        let memory = Arc::new(Memory::default());
        let store = SessionStore::with_secure(memory.clone());
        let cluster = ReviewedCluster {
            source_key: "kubeconfigSource=reviewed".into(),
            fingerprint: ConnectionFingerprint::from_test_seed("reviewed"),
        };
        let (id, _) = issue(&store, session().request, None, None, None, Some(cluster)).unwrap();
        let held = peek(&store, &id, None).unwrap().session.reviewed_cluster;
        assert_eq!(
            held.expect("held in memory").source_key,
            "kubeconfigSource=reviewed"
        );
        let stored = memory.read(&id).unwrap().expect("stored review");
        assert!(!stored.contains("reviewedCluster") && !stored.contains("kubeconfigSource"));
        let restarted = SessionStore::with_secure(memory);
        let read = peek(&restarted, &id, None).unwrap().session;
        assert!(read.reviewed_cluster.is_none());
    }

    #[test]
    fn consume_requires_durable_write_and_is_single_use() {
        let memory = Arc::new(Memory::default());
        let store = SessionStore::with_secure(memory.clone());
        let (id, _) = issue(&store, session().request.clone(), None, None, None, None).unwrap();
        let reviewed = peek(&store, &id, Some(10)).unwrap();
        let competing = peek(&store, &id, Some(10)).unwrap();
        assert!(consume(&store, reviewed).is_ok());
        assert!(consume(&store, competing).is_err());
        let (id, _) = issue(&store, session().request, None, None, None, None).unwrap();
        let reviewed = peek(&store, &id, Some(10)).unwrap();
        *memory.fail_write.lock().unwrap() = true;
        assert!(consume(&store, reviewed).is_err());
        assert!(peek(&store, &id, Some(10)).is_err());
        assert!(memory.values.lock().unwrap().contains_key(&id));
    }

    #[test]
    fn consume_rechecks_expiry_after_review() {
        let memory = Arc::new(Memory::default());
        let store = SessionStore::with_secure(memory.clone());
        let (id, _) = issue(&store, session().request, None, None, None, None).unwrap();
        let mut expired = store.records.lock().unwrap().get(&id).unwrap().clone();
        expired.expires_at = now();
        let fingerprint = serde_json::to_string(&expired).unwrap();
        store.records.lock().unwrap().insert(id.clone(), expired);
        memory
            .values
            .lock()
            .unwrap()
            .insert(id.clone(), fingerprint);
        let reviewed = peek(&store, &id, Some(10)).unwrap();

        assert_eq!(
            consume(&store, reviewed).unwrap_err().message,
            "operation session expired"
        );
    }

    #[test]
    fn changed_session_cannot_be_consumed() {
        let memory = Arc::new(Memory::default());
        let store = SessionStore::with_secure(memory);
        let (id, _) = issue(&store, session().request, None, None, None, None).unwrap();
        let reviewed = peek(&store, &id, Some(10)).unwrap();
        store
            .records
            .lock()
            .unwrap()
            .get_mut(&id)
            .unwrap()
            .expires_at += 1;
        assert_eq!(
            consume(&store, reviewed).unwrap_err().kind,
            AppErrorKind::ArgoOperationUnavailable
        );
    }

    #[test]
    fn concurrent_consumers_have_one_winner_and_tombstone_blocks_restart_replay() {
        let memory = Arc::new(Memory::default());
        let store = Arc::new(SessionStore::with_secure(memory.clone()));
        let (id, _) = issue(&store, session().request, None, None, None, None).unwrap();
        let left_reviewed = peek(&store, &id, Some(10)).unwrap();
        let right_reviewed = peek(&store, &id, Some(10)).unwrap();
        let start = Arc::new(std::sync::Barrier::new(3));
        let (left, right) = std::thread::scope(|scope| {
            let left_store = store.clone();
            let left_start = start.clone();
            let left = scope.spawn(move || {
                left_start.wait();
                consume(&left_store, left_reviewed).is_ok()
            });
            let right_store = store.clone();
            let right_start = start.clone();
            let right = scope.spawn(move || {
                right_start.wait();
                consume(&right_store, right_reviewed).is_ok()
            });
            start.wait();
            (left.join().unwrap(), right.join().unwrap())
        });

        assert_eq!(
            [left, right].into_iter().filter(|result| *result).count(),
            1
        );
        let restarted = SessionStore::with_secure(memory);
        assert!(peek(&restarted, &id, Some(10)).is_err());
    }

    #[test]
    fn two_sessions_of_one_user_cannot_both_run_a_stored_review() {
        let secure = Arc::new(SlowWrites::default());
        let stores = [
            SessionStore::with_secure(secure.clone()),
            SessionStore::with_secure(secure),
        ];
        let (id, _) = issue(&stores[0], session().request, None, None, None, None).unwrap();
        let start = std::sync::Barrier::new(2);
        let consumed = std::thread::scope(|scope| {
            let runs = stores.each_ref().map(|store| {
                let reviewed = peek(store, &id, Some(10)).unwrap();
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    consume(store, reviewed).is_ok()
                })
            });
            runs.map(|run| run.join().unwrap())
        });
        assert_eq!(consumed.into_iter().filter(|ran| *ran).count(), 1);
    }

    #[test]
    fn a_stored_review_is_invisible_to_another_identity() {
        use super::super::credential_store::{in_session_namespace, tests::Memory as SharedMemory};
        use crate::commands::helpers::session_scope::SessionScope;

        let shared: Arc<dyn SharedSecureStore> = Arc::new(SharedMemory::default());
        let store_for = |subject: &str| {
            let secure = SessionScope::new(Some(subject.into()))
                .run_sync(|| in_session_namespace(Arc::clone(&shared)));
            SessionStore::with_secure(Arc::new(SessionCredentialStore(secure)))
        };
        let (id, _) = issue(
            &store_for("oidc:alice"),
            session().request,
            None,
            None,
            None,
            None,
        )
        .unwrap();

        assert!(peek(&store_for("oidc:bob"), &id, Some(10)).is_err());
        assert!(peek(&store_for("oidc:alice"), &id, Some(10)).is_ok());
    }
}
