use crate::models::{
    AppError, AppErrorKind, DebugAttachRequest, PodExecSessionMessage, PodExecSessionRequest,
    PodExecSessionStatus, PodExecSessionSummary,
};
use crate::runtime::Channel;
use futures_util::SinkExt;
use k8s_openapi::{api::core::v1::Pod, apimachinery::pkg::apis::meta::v1::Status};
use kube::api::{Api, AttachParams, AttachedProcess, TerminalSize};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
    task::JoinSet,
};

use super::attach::open_attach;
use super::registry::{
    COMMAND_CAPACITY, ExecCommand, INPUT_CHUNK_BYTES, PodExecRegistry, session_summary,
};
use super::validation::{ValidatedPodExecRequest, validate_attach, validate_request};
use crate::commands::{ClusterAccess, pod_identity::confirm_pod};

pub const EXEC_OUTPUT_CHUNK_BYTES: usize = 4096;

fn send(channel: &Channel<PodExecSessionMessage>, message: PodExecSessionMessage) -> bool {
    channel.send(message).is_ok()
}

fn exit_code_from_status(status: &Status) -> Option<i32> {
    status.details.as_ref().and_then(|details| {
        details.causes.as_ref().and_then(|causes| {
            causes.iter().find_map(|cause| {
                if cause.reason.as_deref() == Some("ExitCode") {
                    cause.message.as_ref()?.parse::<i32>().ok()
                } else {
                    None
                }
            })
        })
    })
}

/// Decodes the longest valid UTF-8 prefix out of `pending`, draining consumed
/// bytes. Bytes belonging to a not-yet-complete multibyte sequence stay
/// buffered for the next read; genuinely invalid bytes become one U+FFFD.
fn take_utf8_prefix(pending: &mut Vec<u8>) -> Option<String> {
    let (valid_up_to, invalid_len) = match std::str::from_utf8(pending) {
        Ok(_) => (pending.len(), 0),
        Err(err) => (err.valid_up_to(), err.error_len().unwrap_or(0)),
    };
    if valid_up_to == 0 && invalid_len == 0 {
        return None;
    }
    let mut data = String::from_utf8_lossy(&pending[..valid_up_to]).into_owned();
    if invalid_len > 0 {
        data.push('\u{FFFD}');
    }
    pending.drain(..valid_up_to + invalid_len);
    Some(data)
}

#[cfg(feature = "bench-support")]
pub fn benchmark_decode_exec_chunks(chunks: &[Vec<u8>]) -> Vec<String> {
    let mut pending = Vec::new();
    let mut output = Vec::new();
    for chunk in chunks {
        pending.extend_from_slice(chunk);
        while let Some(data) = take_utf8_prefix(&mut pending) {
            output.push(data);
        }
    }
    if !pending.is_empty() {
        output.push(String::from_utf8_lossy(&pending).into_owned());
    }
    output
}

async fn read_exec_output(
    session_id: String,
    stream: &'static str,
    mut reader: impl AsyncRead + Unpin,
    channel: Channel<PodExecSessionMessage>,
) -> Result<(), AppError> {
    let mut buffer = [0_u8; EXEC_OUTPUT_CHUNK_BYTES];
    let mut pending = Vec::new();
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) => {
                if !pending.is_empty() {
                    let data = String::from_utf8_lossy(&pending).into_owned();
                    send(
                        &channel,
                        PodExecSessionMessage::Output {
                            session_id: session_id.clone(),
                            stream: stream.to_string(),
                            data,
                        },
                    );
                }
                break;
            }
            Ok(size) => {
                pending.extend_from_slice(&buffer[..size]);
                while let Some(data) = take_utf8_prefix(&mut pending) {
                    if !send(
                        &channel,
                        PodExecSessionMessage::Output {
                            session_id: session_id.clone(),
                            stream: stream.to_string(),
                            data,
                        },
                    ) {
                        return Err(AppError::new(
                            "exec output channel closed",
                            AppErrorKind::Session,
                        ));
                    }
                }
            }
            Err(error) => {
                return Err(
                    AppError::new("Could not read exec output", AppErrorKind::Io)
                        .with_source(error),
                );
            }
        }
    }
    Ok(())
}

/// Exec addresses a Pod by name, so the Pod is checked first. The command must not run in a
/// replacement that nobody confirmed.
async fn open_exec(
    pods: &Api<Pod>,
    request: &ValidatedPodExecRequest,
    params: &AttachParams,
) -> Result<AttachedProcess, String> {
    if request.attach {
        return open_attach(pods, request, params).await;
    }
    if let Some(uid) = &request.pod_uid {
        confirm_pod(pods, &request.pod_name, uid).await?;
    }
    pods.exec(&request.pod_name, request.command.clone(), params)
        .await
        .map_err(|error| error.to_string())
}

async fn run_exec_session(
    summary: PodExecSessionSummary,
    request: ValidatedPodExecRequest,
    access: ClusterAccess,
    commands: mpsc::Receiver<ExecCommand>,
    channel: Channel<PodExecSessionMessage>,
    registry: PodExecRegistry,
) {
    let session_id = summary.id.clone();
    registry.mark_connecting(&session_id);
    send(
        &channel,
        PodExecSessionMessage::Status {
            session_id: session_id.clone(),
            status: PodExecSessionStatus::Connecting,
            message: if request.attach {
                "Attaching to the debug container"
            } else {
                "Opening Kubernetes exec session"
            }
            .to_string(),
        },
    );

    let client = match access.live_session_client(&request.cluster_context).await {
        Ok(client) => client,
        Err(err) => {
            registry.mark_error(&session_id, err.message.clone());
            send(
                &channel,
                PodExecSessionMessage::Error {
                    session_id,
                    message: err.message,
                },
            );
            return;
        }
    };
    let pods: Api<Pod> = Api::namespaced(client, &request.namespace);
    let mut params = AttachParams::default()
        .stdin(request.stdin)
        .stdout(true)
        .stderr(!request.tty)
        .tty(request.tty)
        .max_stdin_buf_size(INPUT_CHUNK_BYTES)
        .max_stdout_buf_size(64 * 1024)
        .max_stderr_buf_size(64 * 1024);
    if let Some(container) = &request.container {
        params = params.container(container.clone());
    }

    let mut attached = match open_exec(&pods, &request, &params).await {
        Ok(attached) => attached,
        Err(message) => {
            registry.mark_error(&session_id, message.clone());
            send(
                &channel,
                PodExecSessionMessage::Error {
                    session_id,
                    message,
                },
            );
            return;
        }
    };

    registry.mark_running(&session_id);
    send(
        &channel,
        PodExecSessionMessage::Status {
            session_id: session_id.clone(),
            status: PodExecSessionStatus::Running,
            message: if request.attach {
                "Attached to the debug container"
            } else {
                "Exec session is running"
            }
            .to_string(),
        },
    );

    let result = drive_exec_io(
        &mut attached,
        &session_id,
        &request,
        commands,
        &channel,
        &registry,
    )
    .await;
    // AttachedProcess owns and aborts its WebSocket task on drop, including errors.
    drop(attached);
    match result {
        Ok(status) => {
            let exit_code = exit_code_from_status(&status);
            registry.mark_exited(&session_id, exit_code);
            send(
                &channel,
                PodExecSessionMessage::Exited {
                    session_id: session_id.clone(),
                    exit_code,
                    reason: status.reason,
                    message: status.message,
                },
            );
        }
        Err(error) => {
            registry.mark_error(&session_id, error.message.clone());
            send(
                &channel,
                PodExecSessionMessage::Error {
                    session_id: session_id.clone(),
                    message: error.message,
                },
            );
        }
    }
    send(&channel, PodExecSessionMessage::Stopped { session_id });
}

async fn drive_exec_io(
    attached: &mut AttachedProcess,
    session_id: &str,
    request: &ValidatedPodExecRequest,
    mut commands: mpsc::Receiver<ExecCommand>,
    channel: &Channel<PodExecSessionMessage>,
    registry: &PodExecRegistry,
) -> Result<Status, AppError> {
    let mut readers = JoinSet::new();
    if let Some(stdout) = attached.stdout() {
        readers.spawn(read_exec_output(
            session_id.to_string(),
            if request.tty { "terminal" } else { "stdout" },
            stdout,
            channel.clone(),
        ));
    }
    if let Some(stderr) = attached.stderr() {
        readers.spawn(read_exec_output(
            session_id.to_string(),
            "stderr",
            stderr,
            channel.clone(),
        ));
    }
    let status = attached.take_status().ok_or_else(|| {
        AppError::new("exec status receiver is unavailable", AppErrorKind::Session)
    })?;
    let mut stdin = attached.stdin();
    let mut terminal_size = attached.terminal_size();
    let status = {
        let input = async {
            if let Some(sender) = terminal_size.as_mut() {
                sender
                    .send(TerminalSize {
                        width: request.terminal_size.cols,
                        height: request.terminal_size.rows,
                    })
                    .await
                    .map_err(|error| {
                        AppError::new("Could not resize exec terminal", AppErrorKind::Session)
                            .with_source(error)
                    })?;
            }
            while let Some(command) = commands.recv().await {
                match command {
                    ExecCommand::Stdin {
                        data,
                        acknowledged,
                        _permit,
                    } => {
                        let result = match stdin.as_mut() {
                            Some(writer) => writer.write_all(&data).await.map_err(|error| {
                                AppError::new("Could not write exec input", AppErrorKind::Io)
                                    .with_source(error)
                            }),
                            None => Err(AppError::new(
                                "exec session stdin is unavailable",
                                AppErrorKind::Session,
                            )),
                        };
                        let _ = acknowledged.send(result.clone());
                        result?;
                    }
                    ExecCommand::Resize(size) => {
                        if let Some(sender) = terminal_size.as_mut() {
                            sender
                                .send(TerminalSize {
                                    width: size.cols,
                                    height: size.rows,
                                })
                                .await
                                .map_err(|error| {
                                    AppError::new(
                                        "Could not resize exec terminal",
                                        AppErrorKind::Session,
                                    )
                                    .with_source(error)
                                })?;
                            registry.mark_terminal_size(session_id, size);
                        }
                    }
                }
            }
            Err::<(), AppError>(AppError::new(
                "exec input channel closed before completion",
                AppErrorKind::Session,
            ))
        };
        tokio::pin!(input, status);
        loop {
            tokio::select! {
                status = &mut status => break status.ok_or_else(|| AppError::new("exec session closed without an exit status", AppErrorKind::Session))?,
                result = &mut input => { result?; unreachable!("input loop returns only on error"); },
                result = readers.join_next(), if !readers.is_empty() => {
                    result.expect("readers is not empty")
                        .map_err(|error| AppError::new("exec output task failed", AppErrorKind::Internal).with_source(error))??;
                }
            }
        }
    };
    drop(stdin);
    drop(terminal_size);
    // Deliver all buffered output before Exited closes the frontend channel.
    while let Some(result) = readers.join_next().await {
        result.map_err(|error| {
            AppError::new("exec output task failed", AppErrorKind::Internal).with_source(error)
        })??;
    }
    Ok(status)
}

pub(super) async fn start_pod_exec_session_in_registry(
    request: PodExecSessionRequest,
    channel: Channel<PodExecSessionMessage>,
    registry: &PodExecRegistry,
) -> Result<PodExecSessionSummary, AppError> {
    let (request, access) = validate_request(&request)?;
    Ok(start(request, access, &channel, registry))
}

pub(super) async fn start_debug_attach_session_in_registry(
    request: DebugAttachRequest,
    channel: Channel<PodExecSessionMessage>,
    registry: &PodExecRegistry,
) -> Result<PodExecSessionSummary, AppError> {
    let (request, access) = validate_attach(&request)?;
    Ok(start(request, access, &channel, registry))
}

/// Registers the session before anything is awaited, so a stop or an ended owner always finds it.
fn start(
    request: ValidatedPodExecRequest,
    access: ClusterAccess,
    channel: &Channel<PodExecSessionMessage>,
    registry: &PodExecRegistry,
) -> PodExecSessionSummary {
    let session_id = registry.session_id();
    let summary = session_summary(session_id.clone(), &request);
    let (commands, command_rx) = mpsc::channel(COMMAND_CAPACITY);
    let pending = registry.insert(summary, commands);
    let summary = pending.summary();
    send(
        channel,
        PodExecSessionMessage::Started {
            session_id: session_id.clone(),
            summary: summary.clone(),
        },
    );
    let registry_for_task = registry.clone();
    let handle = crate::runtime::spawn(run_exec_session(
        summary.clone(),
        request,
        access,
        command_rx,
        channel.clone(),
        registry_for_task,
    ));
    pending.attach(handle)
}

#[cfg(test)]
mod tests {
    use super::{super::validation::validate_request, open_exec, take_utf8_prefix};
    use crate::models::{PodExecConfirmation, PodExecSessionRequest, PodExecTerminalSize};
    use http::{Request, Response};
    use kube::{
        Client,
        api::{Api, AttachParams},
        client::Body,
    };

    // Failure mode: the command runs in a Pod that took over the confirmed Pod's name.
    #[tokio::test]
    async fn exec_never_reaches_a_replaced_pod() {
        let request = PodExecSessionRequest {
            cluster_context: "kind-dev".into(),
            kubeconfig_env_var: None,
            namespace: "default".into(),
            pod_name: "api-0".into(),
            pod_uid: Some("old".into()),
            container: None,
            command: vec!["/bin/sh".into()],
            stdin: true,
            tty: true,
            terminal_size: PodExecTerminalSize { cols: 80, rows: 24 },
            confirmation: PodExecConfirmation {
                acknowledged: true,
                target: "kind-dev/default/Pod/api-0/container/<default>".into(),
                command: "[\"/bin/sh\"]".into(),
            },
        };
        let (request, _) = validate_request(&request).unwrap();
        for (items, refusal) in [
            (
                serde_json::json!([{"metadata": {"name": "api-0", "uid": "new"}}]),
                "The Pod was replaced.",
            ),
            (serde_json::json!([]), "The Pod is gone."),
        ] {
            let (service, mut requests) = tower_test::mock::pair::<Request<Body>, Response<Body>>();
            let pods = Api::namespaced(Client::new(service, "default"), "default");
            let params = AttachParams::default();
            let server = async {
                let (read, reply) = requests.next_request().await.unwrap();
                assert_eq!(read.uri().path(), "/api/v1/namespaces/default/pods");
                let body = serde_json::json!({"metadata": {}, "items": items}).to_string();
                reply.send_response(Response::new(Body::from(body.into_bytes())));
            };
            let (opened, ()) = tokio::join!(open_exec(&pods, &request, &params), server);
            assert_eq!(opened.err().as_deref(), Some(refusal));
        }
    }

    #[test]
    fn keeps_incomplete_multibyte_tail_for_next_chunk() {
        let mut pending = "héllo".as_bytes().to_vec();
        let split = 2; // 'h' plus the first byte of 'é'
        let mut remainder = pending.split_off(split);

        let first = take_utf8_prefix(&mut pending).expect("first chunk");
        assert_eq!(first, "h");
        assert_ne!(pending.len(), 0);

        pending.append(&mut remainder);
        assert_eq!(take_utf8_prefix(&mut pending).expect("rest"), "éllo");
        assert_eq!(pending.len(), 0);
    }

    #[test]
    fn replaces_invalid_bytes_with_replacement_char() {
        let mut pending = vec![b'a', 0xFF, b'b'];

        assert_eq!(take_utf8_prefix(&mut pending).expect("chunk"), "a\u{FFFD}");
        assert_eq!(take_utf8_prefix(&mut pending).expect("rest"), "b");
        assert_eq!(pending.len(), 0);
    }

    #[test]
    fn buffers_entire_incomplete_sequence() {
        let mut pending = "é".as_bytes().to_vec()[..1].to_vec();

        assert!(take_utf8_prefix(&mut pending).is_none());
        assert_eq!(pending.len(), 1);

        pending.push(0xA9);
        assert_eq!(take_utf8_prefix(&mut pending).expect("complete"), "é");
        assert_eq!(pending.len(), 0);
    }
}
