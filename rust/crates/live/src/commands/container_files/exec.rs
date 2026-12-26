//! Runs one fixed command in the reviewed container. No shell is involved.
use super::drained::Drained;
use crate::commands::pod_identity::{confirm_pod, container_status};
use crate::models::{AppError, AppErrorKind, ContainerFileTarget};
use futures_util::{FutureExt, future::BoxFuture};
use k8s_openapi::{api::core::v1::Pod, apimachinery::pkg::apis::meta::v1::Status};
use kube::{
    Client,
    api::{Api, AttachParams},
    client::UpgradeConnectionError,
};
use std::{future::Future, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite},
    task::JoinHandle,
};

pub(super) const CHUNK_BYTES: usize = 64 * 1024;
const STDERR_BYTES: usize = 4 * 1024;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const CHECKSUM_TIMEOUT: Duration = Duration::from_mins(5);
/// The longest a copy waits for the next bytes.
pub(super) const IDLE_TIMEOUT: Duration = Duration::from_mins(2);

pub(super) type Reader = Box<dyn AsyncRead + Send + Unpin>;
pub(super) type Writer = Box<dyn AsyncWrite + Send + Unpin>;

/// One running command. Dropping it closes the connection to the container.
pub(super) struct Process {
    pub(super) stdin: Option<Writer>,
    pub(super) stdout: Reader,
    pub(super) stderr: Reader,
    /// `None` when the connection ended before the command did.
    pub(super) status: BoxFuture<'static, Option<Status>>,
    pub(super) _owner: Box<dyn Send>,
}

/// The reviewed container. Tests script one without a cluster.
pub(super) trait ContainerExec: Clone + Send + Sync + 'static {
    fn container(&self) -> &str;
    /// The Pod, if it and its container are still the ones that were reviewed.
    fn check(&self) -> impl Future<Output = Result<Pod, AppError>> + Send;
    /// Checks the Pod again and starts `command`.
    fn start(
        &self,
        command: Vec<String>,
        stdin: bool,
    ) -> impl Future<Output = Result<Process, AppError>> + Send;
}

#[derive(Clone)]
pub(super) struct PodContainer {
    pods: Api<Pod>,
    target: ContainerFileTarget,
    /// The container run that was reviewed. A restart starts from a fresh file system.
    run: Option<String>,
}

impl PodContainer {
    pub(super) fn new(client: Client, target: ContainerFileTarget, run: Option<String>) -> Self {
        Self {
            pods: Api::namespaced(client, &target.namespace),
            target,
            run,
        }
    }
}

fn target_changed(message: impl Into<String>) -> AppError {
    AppError::new(message, AppErrorKind::LiveSessionTargetUnavailable)
}

/// The ID of the container's current run.
pub(super) fn running(pod: &Pod, container: &str) -> Result<String, AppError> {
    container_status(pod, container)
        .filter(|status| {
            status
                .state
                .as_ref()
                .is_some_and(|state| state.running.is_some())
        })
        .and_then(|status| status.container_id.clone())
        .ok_or_else(|| target_changed(format!("Container {container} is not running.")))
}

pub(super) fn check_run(pod: &Pod, container: &str, run: Option<&str>) -> Result<(), AppError> {
    let current = running(pod, container)?;
    if run.is_some_and(|run| run != current) {
        return Err(target_changed(format!(
            "Container {container} restarted since the review."
        )));
    }
    Ok(())
}

impl ContainerExec for PodContainer {
    fn container(&self) -> &str {
        &self.target.container
    }

    async fn check(&self) -> Result<Pod, AppError> {
        let target = &self.target;
        let pod = confirm_pod(&self.pods, &target.pod_name, &target.pod_uid)
            .await
            .map_err(target_changed)?;
        check_run(&pod, &target.container, self.run.as_deref())?;
        Ok(pod)
    }

    async fn start(&self, command: Vec<String>, stdin: bool) -> Result<Process, AppError> {
        self.check().await?;
        let params = AttachParams::default()
            .container(self.target.container.clone())
            .stdin(stdin)
            .stdout(true)
            .stderr(true)
            .tty(false)
            .max_stdin_buf_size(CHUNK_BYTES)
            .max_stdout_buf_size(CHUNK_BYTES)
            .max_stderr_buf_size(CHUNK_BYTES);
        let mut attached = self
            .pods
            .exec(&self.target.pod_name, command, &params)
            .await
            .map_err(|error| self.refused(error))?;
        let (Some(stdout), Some(stderr), Some(status)) =
            (attached.stdout(), attached.stderr(), attached.take_status())
        else {
            return Err(AppError::new(
                "The exec streams are unavailable.",
                AppErrorKind::Internal,
            ));
        };
        let writer = attached.stdin().map(|writer| Box::new(writer) as Writer);
        // The end of the input ends a command that reads one.
        let (stdout, owner): (Reader, Box<dyn Send>) = if stdin {
            (Box::new(stdout), Box::new(attached))
        } else {
            (Box::new(Drained::new(stdout, attached)), Box::new(()))
        };
        Ok(Process {
            stdin: writer,
            stdout,
            stderr: Box::new(stderr),
            status: status.boxed(),
            _owner: owner,
        })
    }
}

impl PodContainer {
    fn refused(&self, error: kube::Error) -> AppError {
        let denied = matches!(
            &error,
            kube::Error::UpgradeConnection(UpgradeConnectionError::ProtocolSwitch(status))
                if status.as_u16() == 403
        ) || matches!(&error, kube::Error::Api(status) if status.code == 403);
        if denied {
            return AppError::new(
                format!(
                    "Kubernetes denied exec into Pods in namespace {}.",
                    self.target.namespace
                ),
                AppErrorKind::Forbidden,
            )
            .with_source(error);
        }
        error.into()
    }
}

/// How a command ended.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Exit {
    Success,
    /// The container has no such program.
    Missing,
    Failed(Option<i32>),
    /// The connection ended first.
    Lost,
}

pub(super) fn exit(status: Option<&Status>) -> Exit {
    let Some(status) = status else {
        return Exit::Lost;
    };
    if status.status.as_deref() == Some("Success") {
        return Exit::Success;
    }
    let message = status.message.as_deref().unwrap_or_default();
    let code = status
        .details
        .iter()
        .flat_map(|details| details.causes.iter().flatten())
        .find(|cause| cause.reason.as_deref() == Some("ExitCode"))
        .and_then(|cause| cause.message.as_ref()?.parse().ok());
    let not_started = message.contains("executable file not found")
        || message.contains("exec: ") && message.contains("no such file or directory");
    if not_started || matches!(code, Some(126 | 127)) {
        return Exit::Missing;
    }
    Exit::Failed(code)
}

pub(super) fn command(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}

/// The start of a stream as text. The rest is read and dropped, so the command never blocks on it.
pub(super) fn collect(mut reader: Reader) -> JoinHandle<String> {
    tokio::spawn(async move {
        let mut kept = Vec::new();
        let mut buffer = [0_u8; 1024];
        while let Ok(size @ 1..) = reader.read(&mut buffer).await {
            let room = STDERR_BYTES - kept.len();
            kept.extend_from_slice(&buffer[..size.min(room)]);
        }
        String::from_utf8_lossy(&kept).trim().to_owned()
    })
}

pub(super) struct Output {
    pub(super) stdout: Vec<u8>,
    pub(super) stderr: String,
    pub(super) exit: Exit,
    /// The command wrote more than the limit and was stopped.
    pub(super) cut: bool,
}

/// Runs a command that only reports, within a time and an output limit.
pub(super) async fn run<E: ContainerExec>(
    exec: &E,
    parts: &[&str],
    max_output: usize,
) -> Result<Output, AppError> {
    run_within(exec, parts, max_output, COMMAND_TIMEOUT).await
}

pub(super) async fn run_within<E: ContainerExec>(
    exec: &E,
    parts: &[&str],
    max_output: usize,
    limit: Duration,
) -> Result<Output, AppError> {
    let read = async {
        let mut process = exec.start(command(parts), false).await?;
        let stderr = collect(process.stderr);
        let mut stdout = Vec::new();
        let mut buffer = vec![0_u8; 16 * 1024];
        while let Ok(size @ 1..) = process.stdout.read(&mut buffer).await {
            stdout.extend_from_slice(&buffer[..size]);
            if stdout.len() > max_output {
                stdout.truncate(max_output);
                return Ok(Output {
                    stdout,
                    stderr: String::new(),
                    exit: Exit::Success,
                    cut: true,
                });
            }
        }
        let status = process.status.await;
        Ok(Output {
            stdout,
            stderr: stderr.await.unwrap_or_default(),
            exit: exit(status.as_ref()),
            cut: false,
        })
    };
    tokio::time::timeout(limit, read).await.unwrap_or_else(|_| {
        Err(AppError::new(
            "The container did not answer in time.",
            AppErrorKind::Network,
        ))
    })
}

pub(super) fn missing(container: &str, tool: &str) -> AppError {
    AppError::new(
        format!("Container {container} has no {tool}. Use a debug container to reach its files."),
        AppErrorKind::UnsupportedOperation,
    )
}

/// The error of a command that did not succeed, with what the tool itself said.
pub(super) fn failed(container: &str, tool: &str, exit: &Exit, stderr: &str) -> AppError {
    match exit {
        Exit::Missing => missing(container, tool),
        Exit::Lost => AppError::new(
            "The connection to the container ended.",
            AppErrorKind::Network,
        ),
        Exit::Success | Exit::Failed(_) if stderr.contains("Permission denied") => AppError::new(
            format!("The user of container {container} may not do this: {stderr}"),
            AppErrorKind::Cluster,
        ),
        Exit::Success | Exit::Failed(_) => {
            let said = if stderr.is_empty() {
                "it gave no reason"
            } else {
                stderr
            };
            AppError::new(
                format!("{tool} failed in container {container}: {said}"),
                AppErrorKind::Cluster,
            )
        }
    }
}

pub(super) enum Checksum {
    Sha256(String),
    NoTool,
    /// The tool failed, took too long or could not be reached.
    Unavailable,
}

/// The digest the container computes itself.
pub(super) async fn checksum<E: ContainerExec>(exec: &E, path: &str) -> Checksum {
    let Ok(output) = run_within(exec, &["sha256sum", "--", path], 8192, CHECKSUM_TIMEOUT).await
    else {
        return Checksum::Unavailable;
    };
    match output.exit {
        Exit::Missing => Checksum::NoTool,
        Exit::Success => {
            let text = String::from_utf8_lossy(&output.stdout);
            // A leading backslash marks a file name that the tool escaped.
            let digest = text.trim_start_matches('\\').split(' ').next();
            digest
                .filter(|digest| is_sha256(digest))
                .map_or(Checksum::Unavailable, |digest| {
                    Checksum::Sha256(digest.to_owned())
                })
        }
        _ => Checksum::Unavailable,
    }
}

pub(super) fn is_sha256(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}
