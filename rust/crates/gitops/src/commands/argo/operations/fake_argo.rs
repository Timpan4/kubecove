//! A scripted Argo CD server that records the writes it receives.
use super::tests::{cluster, connection, store};
use super::*;
use crate::commands::FIXED_SOURCE_KEY;
use std::sync::{
    Mutex,
    atomic::{AtomicU16, Ordering},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

/// The write answer that closes the connection instead of replying.
pub(super) const NO_ANSWER: u16 = 0;

pub(super) struct FakeArgo {
    pub(super) application: Mutex<Value>,
    pub(super) actions: Mutex<Value>,
    pub(super) write_status: AtomicU16,
    pub(super) write_message: Mutex<&'static str>,
    writes: Mutex<Vec<(String, Value)>>,
}

impl FakeArgo {
    pub(super) fn set_actions(&self, actions: Value) {
        *self.actions.lock().unwrap() = json!({ "actions": actions });
    }

    /// Each write as its method and target, and its body.
    pub(super) fn writes(&self) -> Vec<(String, Value)> {
        self.writes.lock().unwrap().clone()
    }

    fn answer(&self, request: &str, body: &[u8]) -> Option<(u16, Value)> {
        let line = request.lines().next().unwrap_or_default();
        let target = line.strip_suffix(" HTTP/1.1").unwrap_or(line).to_owned();
        if target.starts_with("GET ") && !target.contains("refresh=") {
            let source = if target.contains("/resource/actions?") {
                &self.actions
            } else {
                &self.application
            };
            return Some((200, source.lock().unwrap().clone()));
        }
        // `server.enforceContentTypes`, on by default, answers before Argo CD handles the request.
        let json = request
            .lines()
            .filter_map(|line| line.split_once(':'))
            .any(|(name, value)| {
                name.eq_ignore_ascii_case("content-type") && value.trim() == "application/json"
            });
        if !json && !target.starts_with("GET ") {
            return Some((415, Value::Null));
        }
        let payload = serde_json::from_slice(body).unwrap_or(Value::Null);
        self.writes.lock().unwrap().push((target, payload));
        match self.write_status.load(Ordering::SeqCst) {
            NO_ANSWER => None,
            status => Some((
                status,
                json!({ "message": *self.write_message.lock().unwrap() }),
            )),
        }
    }
}

async fn serve(mut socket: TcpStream, argo: &FakeArgo) {
    let mut received = Vec::new();
    let mut buffer = [0; 4096];
    let (headers, body) = loop {
        let read = socket.read(&mut buffer).await.unwrap_or(0);
        if read == 0 {
            return;
        }
        received.extend_from_slice(&buffer[..read]);
        let Some(end) = received.windows(4).position(|part| part == b"\r\n\r\n") else {
            continue;
        };
        let headers = String::from_utf8_lossy(&received[..end]).into_owned();
        let length = headers
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, value)| value.trim().parse::<usize>().ok())
            .unwrap_or(0);
        if received.len() >= end + 4 + length {
            break (headers, received[end + 4..].to_vec());
        }
    };
    let Some((status, answer)) = argo.answer(&headers, &body) else {
        return;
    };
    let answer = answer.to_string();
    let head = format!(
        "HTTP/1.1 {status} Fixture\r\ncontent-type: application/json\r\ncontent-length: {}\r\n",
        answer.len()
    );
    let response = format!("{head}connection: close\r\n\r\n{answer}");
    let _ = socket.write_all(response.as_bytes()).await;
}

pub(super) struct Fixture {
    pub(super) argo: Arc<FakeArgo>,
    store: super::super::ArgoConnectionStore,
}

impl Fixture {
    pub(super) async fn new(application: Value) -> Self {
        let argo = Arc::new(FakeArgo {
            application: Mutex::new(application),
            actions: Mutex::new(json!({ "actions": [] })),
            write_status: AtomicU16::new(200),
            write_message: Mutex::new("fixture answer"),
            writes: Mutex::default(),
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let url = format!("http://{}", listener.local_addr().unwrap());
        let served = argo.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                serve(socket, &served).await;
            }
        });
        let mut connected = Arc::into_inner(connection("generation")).expect("only owner");
        connected.profile.url = url;
        let store = store();
        store
            .replace_connection("server".into(), Arc::new(connected))
            .await
            .unwrap();
        Self { argo, store }
    }

    /// Keeps every operation waiting for its connection until the guard is dropped.
    pub(super) async fn hold_connection(&self) -> tokio::sync::OwnedMutexGuard<()> {
        let gate = self.store.lock_connections().unwrap()["server"]
            .gate
            .clone();
        gate.lock_owned().await
    }

    pub(super) async fn review(
        &self,
        request: ArgoOperationRequest,
    ) -> Result<ArgoOperationPreflight, AppError> {
        cluster()
            .scope()
            .run(preflight_argo_operation_for_store(&self.store, request))
            .await
    }

    pub(super) async fn execute(
        &self,
        review: &ArgoOperationPreflight,
    ) -> Result<ArgoOperationResult, AppError> {
        let session_id = review.session_id.clone().expect("session");
        cluster()
            .scope()
            .run(run_argo_operation_for_store(
                &self.store,
                ArgoOperationConfirmation {
                    confirmation: session_id.clone(),
                    session_id,
                },
            ))
            .await
    }
}

/// A connected request about Application `shop` in `namespace`.
pub(super) fn request(action: &str, namespace: &str) -> ArgoOperationRequest {
    ArgoOperationRequest {
        transport: "connected".into(),
        action: action.into(),
        connection_id: Some("server".into()),
        cluster_context: Some("cluster".into()),
        kubeconfig_env_var: Some(FIXED_SOURCE_KEY.into()),
        application: ArgoApplicationRef {
            name: "shop".into(),
            namespace: Some(namespace.into()),
            workspace_id: Some("workspace".into()),
            ..Default::default()
        },
        ..Default::default()
    }
}
