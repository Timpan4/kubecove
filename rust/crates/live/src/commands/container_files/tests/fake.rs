//! A container with a small file system. It runs the fixed commands of a transfer, and a test
//! chooses which one fails, hangs or meets a change.
use super::super::exec::{ContainerExec, Process};
use super::super::local::Sha256Digest;
use crate::models::{AppError, AppErrorKind};
use futures_util::FutureExt;
use k8s_openapi::{
    api::core::v1::Pod,
    apimachinery::pkg::apis::meta::v1::{Status, StatusCause, StatusDetails},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, duplex},
    sync::oneshot,
};

pub(super) const FILE: u32 = 0o100_644;
pub(super) const DIRECTORY: u32 = 0o040_755;
pub(super) const LINK: u32 = 0o120_777;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Fault {
    /// The command does its work, but its answer is lost.
    Lost,
    /// The command never ends.
    Hang,
}

type Change = Box<dyn FnOnce(&mut State) + Send>;

#[derive(Default)]
pub(super) struct State {
    pub(super) files: BTreeMap<String, (u32, Vec<u8>)>,
    pub(super) missing: BTreeSet<&'static str>,
    pub(super) faults: BTreeMap<&'static str, Fault>,
    /// Runs once, right before the named tool does.
    pub(super) changes: BTreeMap<&'static str, Change>,
    pub(super) replaced: bool,
    pub(super) lacks_mv_t: bool,
    pub(super) identities: BTreeMap<String, (u64, u64)>,
    /// The container's user may read nothing that starts with this.
    pub(super) denied: Option<&'static str>,
    pub(super) pod: Pod,
    /// What `cat` and `tar -c` write instead of the file.
    pub(super) output: Option<Vec<u8>>,
    pub(super) log: Vec<Vec<String>>,
}

#[derive(Clone, Default)]
pub(super) struct FakeContainer(pub(super) Arc<Mutex<State>>);

impl FakeContainer {
    pub(super) fn new(files: &[(&str, u32, &[u8])]) -> Self {
        let fake = Self::default();
        for (path, mode, bytes) in files {
            fake.with(|state| {
                state
                    .files
                    .insert((*path).to_owned(), (*mode, bytes.to_vec()));
            });
        }
        fake
    }

    pub(super) fn with<T>(&self, read: impl FnOnce(&mut State) -> T) -> T {
        read(&mut self.0.lock().unwrap())
    }

    pub(super) fn paths(&self) -> Vec<String> {
        self.with(|state| state.files.keys().cloned().collect())
    }

    pub(super) fn ran(&self, tool: &str) -> usize {
        self.with(|state| {
            state
                .log
                .iter()
                .filter(|command| command[0] == tool)
                .count()
        })
    }
}

type Answer = Result<Vec<u8>, String>;

/// A directory exists as soon as something is in it.
fn stat_line(state: &State, path: &str) -> Option<String> {
    let path = &followed(state, path);
    let (mode, size) = match state.files.get(path) {
        Some((mode, bytes)) => (*mode, bytes.len()),
        None if state
            .files
            .keys()
            .any(|key| key.starts_with(&format!("{path}/"))) =>
        {
            (DIRECTORY, 0)
        }
        None => return None,
    };
    let (device, inode) = state
        .identities
        .get(path)
        .copied()
        .unwrap_or((1, if mode == DIRECTORY { 2 } else { 3 }));
    Some(format!("{mode:x} {size} 1700000000 {device} {inode}"))
}

/// `path` with the links above its last part followed, as the kernel does.
fn followed(state: &State, path: &str) -> String {
    let mut path = path.to_owned();
    for _ in 0..10 {
        let link = path.match_indices('/').skip(1).find_map(|(end, _)| {
            let (mode, target) = state.files.get(&path[..end])?;
            (*mode == LINK && !target.is_empty()).then_some((end, target))
        });
        let Some((end, target)) = link else { break };
        let target = String::from_utf8(target.clone()).unwrap();
        let rest = path[end..].to_owned();
        let mut base = if target.starts_with('/') {
            String::new()
        } else {
            path[..path[..end].rfind('/').unwrap()].to_owned()
        };
        for part in target.split('/').filter(|part| !part.is_empty()) {
            if part == ".." {
                base.truncate(base.rfind('/').unwrap_or_default());
            } else {
                base = format!("{base}/{part}");
            }
        }
        path = base + &rest;
    }
    path
}

fn answer(state: &mut State, command: &[String]) -> Answer {
    let last = command.last().unwrap().clone();
    let path = if last.len() > 1 {
        last.trim_end_matches('/').to_owned()
    } else {
        last.clone()
    };
    let none = || format!("{}: {path}: No such file or directory", command[0]);
    match command[0].as_str() {
        _ if last == "--help" => Ok(Vec::new()),
        "stat" => {
            let mut text = String::new();
            for path in command.iter().skip_while(|part| *part != "--").skip(1) {
                // A slash at the end follows the link before it.
                let followed = followed(state, path);
                let path = path_of(&followed);
                if state.denied.is_some_and(|denied| path.starts_with(denied)) {
                    return Err(format!("stat: can't stat '{path}': Permission denied"));
                }
                let line = format!("{}\n", stat_line(state, path).ok_or_else(none)?);
                text += &line;
            }
            Ok(text.into_bytes())
        }
        "readlink" => match state.files.get(&followed(state, &path)) {
            Some((LINK, target)) => Ok([target.as_slice(), b"\n"].concat()),
            _ => Err(String::new()),
        },
        "cat" | "tar" => match state.output.take() {
            Some(output) => Ok(output),
            None => state
                .files
                .get(&path)
                .map(|(_, bytes)| bytes.clone())
                .ok_or_else(none),
        },
        "sha256sum" => {
            let (_, bytes) = state.files.get(&path).ok_or_else(none)?;
            let hex = sha256(bytes);
            Ok(format!("{hex}  {path}\n").into_bytes())
        }
        "rm" => {
            state.files.remove(&path);
            Ok(Vec::new())
        }
        "mv" => {
            if state.lacks_mv_t && command[2] == "-T" {
                return Err("mv: invalid option -- T".into());
            }
            if command[2] != "-T" {
                return Err("mv: expected exact destination".into());
            }
            if state
                .files
                .get(&path)
                .is_some_and(|(mode, _)| *mode == DIRECTORY)
            {
                return Err("mv: destination is a directory".into());
            }
            if command[1] == "-n" && state.files.contains_key(&path) {
                return Ok(Vec::new());
            }
            let moved = state.files.remove(&command[4]).ok_or_else(none)?;
            state.files.insert(path, moved);
            Ok(Vec::new())
        }
        "find" if command.get(4).is_some_and(|arg| arg == "-type") => {
            assert_eq!(&command[2..5], ["-maxdepth", "0", "-type"]);
            assert_eq!(command[6], "-inum");
            assert_eq!(&command[8..10], ["-exec", "mv"]);
            assert_eq!(&command[15..], [";", "-print"]);
            let guard = &command[1];
            let line = stat_line(state, guard).ok_or_else(none)?;
            let mode = u32::from_str_radix(line.split_whitespace().next().unwrap(), 16).unwrap();
            let matches_type = matches!(
                (command[5].as_str(), mode & 0o170_000),
                ("d", 0o040_000) | ("f", 0o100_000)
            );
            if !matches_type || line.split_whitespace().last() != Some(command[7].as_str()) {
                return Ok(Vec::new());
            }
            let mv = &command[9..15];
            state.log.push(mv.to_vec());
            match answer(state, mv) {
                Ok(_) => Ok(format!("{guard}\n").into_bytes()),
                Err(_) => Ok(Vec::new()),
            }
        }
        "find" => {
            let directory = &command[1];
            if !state.files.contains_key(path_of(directory)) {
                return Err(format!("find: {directory}: No such file or directory"));
            }
            let format = &command[9];
            let marker = format.split(' ').next().unwrap();
            let mut text = String::new();
            for child in children(state, directory) {
                let line = stat_line(state, &format!("{directory}{child}")).unwrap();
                let line = format!("{marker} {line} {directory}{child}\n");
                text += &line;
            }
            Ok(text.into_bytes())
        }
        "ls" => {
            let mut text = String::new();
            for child in children(state, &last) {
                let (mode, _) = state.files[&format!("{last}{child}")];
                let line = format!("{child}{}\n", if mode == DIRECTORY { "/" } else { "" });
                text += &line;
            }
            Ok(text.into_bytes())
        }
        tool => panic!("unexpected command {tool}"),
    }
}

fn path_of(directory: &str) -> &str {
    match directory.trim_end_matches('/') {
        "" => "/",
        path => path,
    }
}

fn children(state: &State, directory: &str) -> Vec<String> {
    state
        .files
        .keys()
        .filter_map(|path| path.strip_prefix(directory))
        .filter(|name| !name.is_empty() && !name.contains('/'))
        .map(str::to_owned)
        .collect()
}

pub(super) fn sha256(bytes: &[u8]) -> String {
    let mut digest = Sha256Digest::default();
    digest.update(bytes);
    digest.hex()
}

pub(super) fn success() -> Status {
    Status {
        status: Some("Success".into()),
        ..Status::default()
    }
}

pub(super) fn failure(message: &str, code: Option<i32>) -> Status {
    Status {
        status: Some("Failure".into()),
        message: Some(message.into()),
        details: code.map(|code| StatusDetails {
            causes: Some(vec![StatusCause {
                reason: Some("ExitCode".into()),
                message: Some(code.to_string()),
                ..StatusCause::default()
            }]),
            ..StatusDetails::default()
        }),
        ..Status::default()
    }
}

/// Reads the archive as `tar -x` does: the file is there from its header on.
async fn unpack(
    fake: FakeContainer,
    directory: String,
    mut stdin: tokio::io::DuplexStream,
) -> bool {
    let mut header = [0_u8; 512];
    if stdin.read_exact(&mut header).await.is_err() {
        return false;
    }
    let field = |range: std::ops::Range<usize>| {
        String::from_utf8_lossy(&header[range])
            .trim_matches(['\0', ' '])
            .to_owned()
    };
    let path = format!("{}/{}", directory.trim_end_matches('/'), field(0..100));
    let mode = 0o100_000 | u32::from_str_radix(&field(100..108), 8).unwrap();
    let size = usize::from_str_radix(&field(124..136), 8).unwrap();
    fake.with(|state| state.files.insert(path.clone(), (mode, Vec::new())));
    let mut rest = Vec::new();
    let _ = stdin.read_to_end(&mut rest).await;
    let whole = rest.len() >= size.next_multiple_of(512) + 1024;
    rest.truncate(size);
    fake.with(|state| {
        if let Some(file) = state.files.get_mut(&path) {
            file.1 = rest;
        }
    });
    whole
}

impl ContainerExec for FakeContainer {
    fn container(&self) -> &'static str {
        "app"
    }

    fn check(&self) -> impl Future<Output = Result<Pod, AppError>> + Send {
        std::future::ready(self.with(|state| {
            if state.replaced {
                return Err(AppError::new(
                    "The Pod was replaced.",
                    AppErrorKind::LiveSessionTargetUnavailable,
                ));
            }
            Ok(state.pod.clone())
        }))
    }

    async fn start(&self, command: Vec<String>, stdin: bool) -> Result<Process, AppError> {
        let tool = command[0].clone();
        let change = self.with(|state| {
            let help = command.last().is_some_and(|last| last == "--help");
            (!help)
                .then(|| state.changes.remove(tool.as_str()))
                .flatten()
        });
        if let Some(change) = change {
            self.with(change);
        }
        self.check().await?;
        let (missing, fault) = self.with(|state| {
            state.log.push(command.clone());
            (
                state.missing.contains(tool.as_str()),
                state.faults.get(tool.as_str()).copied(),
            )
        });
        let (mut stdout, stdout_reader) = duplex(64 * 1024);
        let (mut stderr, stderr_reader) = duplex(64 * 1024);
        let (writer, stdin_reader) = duplex(64 * 1024);
        let (sender, status) = oneshot::channel();
        let fake = self.clone();
        let task = tokio::spawn(async move {
            if missing {
                let message = format!("exec: \"{tool}\": executable file not found in $PATH");
                let _ = sender.send(failure(&message, None));
                return;
            }
            if fault == Some(Fault::Hang) {
                std::future::pending::<()>().await;
            }
            let ended = if stdin {
                let directory = command.last().unwrap().clone();
                if unpack(fake, directory, stdin_reader).await {
                    success()
                } else {
                    failure("command terminated", Some(1))
                }
            } else {
                drop(stdin_reader);
                match fake.with(|state| answer(state, &command)) {
                    Ok(bytes) => {
                        let _ = stdout.write_all(&bytes).await;
                        success()
                    }
                    Err(message) => {
                        let _ = stderr.write_all(message.as_bytes()).await;
                        failure("command terminated", Some(1))
                    }
                }
            };
            if fault != Some(Fault::Lost) {
                let _ = sender.send(ended);
            }
        });
        Ok(Process {
            stdin: stdin.then(|| Box::new(writer) as _),
            stdout: Box::new(stdout_reader),
            stderr: Box::new(stderr_reader),
            status: status.map(Result::ok).boxed(),
            _owner: Box::new(AbortOnDrop(task)),
        })
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}
