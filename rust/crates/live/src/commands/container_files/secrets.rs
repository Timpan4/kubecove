//! Refuses a download that would copy Secret values or the node's files off the cluster (ADR 0049).
//!
//! The path is resolved the way the kernel does it, one link at a time and with the container's own
//! answers. `readlink -f` would not do: it reads `/proc/<pid>/root` as a link to `/`, and so names a
//! path in the wrong container.
use super::exec::{ContainerExec, Exit, run};
use super::listing::{not_found, stat_all};
use super::path::is_within;
use super::review::{containers, without_run_link};
use crate::models::{AppError, AppErrorKind, ContainerFileKind};
use k8s_openapi::api::core::v1::{Pod, Volume};

/// As many as Linux follows in one path.
const MAX_LINKS: usize = 40;
/// Paths in one command. They travel in the URL of the exec request.
const STAT_BATCH: usize = 8;

const NEVER_COPIED: &str = "KubeCove does not copy Secret values out of a container.";
/// A `hostPath` volume can hold the node's `/proc` and the kubelet's copy of every Secret there.
const NODE_FILES: &str = "KubeCove does not copy the node's files, which can hold Secret values.";
pub(super) const ROOT_REFUSED: &str =
    "The root directory cannot be copied. Pick a directory in it.";

fn refuse(message: String) -> AppError {
    AppError::new(message, AppErrorKind::Validation)
}

/// Checks the container's current mounts and links. Call it for the review and again before the
/// copy.
pub(super) async fn check<E: ContainerExec>(
    exec: &E,
    pod: &Pod,
    path: &str,
) -> Result<(), AppError> {
    let place = match resolve(exec, path, Follow::Read).await {
        Err(error) if error.kind == AppErrorKind::NotFound => {
            return Err(not_found(path, exec.container()));
        }
        place => place?,
    };
    if place.path == "/" {
        // It holds /proc.
        return Err(refuse(ROOT_REFUSED.into()));
    }
    let host_pid = pod.spec.as_ref().and_then(|spec| spec.host_pid);
    if !place.root.is_empty() && host_pid.unwrap_or_default() {
        return Err(refuse(format!(
            "{path} can be on the node, because the Pod uses hostPID. {NODE_FILES}"
        )));
    }
    // Another process can belong to any container of the Pod.
    let container = place.root.is_empty().then(|| exec.container());
    let mut included = Vec::new();
    for mount in refused_mounts(pod, container) {
        let mounted = mounted_at(exec, &place.root, mount.path, path).await?;
        let volume = format!("{} volume {} ({})", mount.kind, mount.volume, mount.path);
        if mounted.iter().any(|mount| is_within(&place.path, mount)) {
            return Err(refuse(format!("{path} is on {volume}. {}", mount.reason)));
        }
        if mounted.iter().any(|mount| is_within(mount, &place.path)) {
            included.push((volume, mount.reason));
        }
    }
    if included.is_empty() {
        return Ok(());
    }
    included.sort();
    included.dedup();
    let reasons: Vec<_> = [NEVER_COPIED, NODE_FILES]
        .into_iter()
        .filter(|reason| included.iter().any(|(_, given)| given == reason))
        .collect();
    let volumes: Vec<_> = included.into_iter().map(|(volume, _)| volume).collect();
    Err(refuse(format!(
        "{path} contains {}. {} Download a narrower directory instead.",
        volumes.join(", "),
        reasons.join(" ")
    )))
}

/// The directory an upload to `directory` writes in. Refuses the kernel's file systems. Below `/proc`
/// the file can land in another container or on the node, which the review could not say.
pub(super) async fn upload_directory<E: ContainerExec>(
    exec: &E,
    directory: &str,
) -> Result<String, AppError> {
    Ok(resolve(exec, directory, Follow::Write).await?.path)
}

/// Where the container with this `root` has the mount: one path, or each possible one when nothing is
/// there. Nowhere when it is in one of the kernel's file systems, which no copy can reach. An error
/// when the mount could be anywhere, also at `asked`.
pub(super) async fn mounted_at<E: ContainerExec>(
    exec: &E,
    root: &str,
    mount: &str,
    asked: &str,
) -> Result<Vec<String>, AppError> {
    let unsure = |error: AppError| match error.kind {
        AppErrorKind::Cluster | AppErrorKind::Validation => unresolved(exec, asked),
        _ => error,
    };
    let mount = plain_mount(exec, root, mount).await.map_err(unsure)?;
    if ["/proc", "/sys", "/dev"]
        .iter()
        .any(|kernel| is_within(&mount, kernel))
    {
        return Ok(Vec::new());
    }
    match resolve(exec, &format!("{root}{mount}"), Follow::Mount).await {
        Ok(place) => Ok(vec![place.path]),
        Err(error) if error.kind == AppErrorKind::NotFound => {
            Ok(vec![without_run_link(&mount), mount])
        }
        Err(error) => Err(unsure(error)),
    }
}

/// The mount path without `.` and `..`, which Kubernetes accepts, and from the root also when it is
/// relative. Runtimes differ in what `..` means after a link, so that is an error.
async fn plain_mount<E: ContainerExec>(
    exec: &E,
    root: &str,
    mount: &str,
) -> Result<String, AppError> {
    let mut parts: Vec<&str> = Vec::new();
    for part in mount.split('/').filter(|part| !matches!(*part, "" | ".")) {
        if part != ".." {
            parts.push(part);
            continue;
        }
        if parts.is_empty() {
            continue;
        }
        let parent = format!("/{}", parts.join("/"));
        match resolve(exec, &format!("{root}{parent}"), Follow::Mount).await {
            Ok(place) if place.path != parent => return Err(unresolved(exec, mount)),
            Err(error) if error.kind != AppErrorKind::NotFound => return Err(error),
            _ => {
                parts.pop();
            }
        }
    }
    Ok(format!("/{}", parts.join("/")))
}

struct RefusedMount<'a> {
    path: &'a str,
    volume: &'a str,
    kind: &'static str,
    reason: &'static str,
}

/// The Secret and `hostPath` mounts of one container, or of all of them.
fn refused_mounts<'a>(pod: &'a Pod, container: Option<&str>) -> Vec<RefusedMount<'a>> {
    let volumes = pod
        .spec
        .as_ref()
        .and_then(|spec| spec.volumes.as_deref())
        .unwrap_or_default();
    containers(pod)
        .filter(|(name, _, _)| container.is_none_or(|container| container == *name))
        .flat_map(|(_, mounts, _)| mounts)
        .filter_map(|mount| {
            let volume = volumes.iter().find(|volume| volume.name == mount.name)?;
            let (kind, reason) = match secret_kind(volume) {
                Some(kind) => (kind, NEVER_COPIED),
                None => ("hostPath", volume.host_path.as_ref().map(|_| NODE_FILES)?),
            };
            Some(RefusedMount {
                path: mount.mount_path.trim_end_matches('/'),
                volume: &mount.name,
                kind,
                reason,
            })
        })
        .collect()
}

fn secret_kind(volume: &Volume) -> Option<&'static str> {
    if volume.secret.is_some() {
        return Some("Secret");
    }
    let sources = volume
        .projected
        .as_ref()
        .and_then(|projected| projected.sources.as_deref())
        .unwrap_or_default();
    if sources
        .iter()
        .any(|source| source.secret.is_some() || source.service_account_token.is_some())
    {
        return Some("projected Secret or token");
    }
    // The kubelet writes the private key next to the certificate.
    sources
        .iter()
        .any(|source| source.pod_certificate.is_some())
        .then_some("projected certificate key")
}

/// A path without links. `root` is empty, or `/proc/<pid>/root` for the file system of another
/// process.
#[derive(Debug)]
struct Place {
    root: String,
    path: String,
}

/// Splits off the root and refuses the kernel's own file systems.
fn place<'a>(
    parts: &'a [String],
    asked: &str,
    follow: Follow,
) -> Result<(String, &'a [String]), AppError> {
    let first = parts.first().map(String::as_str);
    if follow == Follow::Write
        && let Some(kernel @ ("proc" | "sys" | "dev")) = first
    {
        return Err(refuse(format!(
            "Nothing can be uploaded to {asked}. KubeCove writes no files below /{kernel}."
        )));
    }
    let (root, inner) = match parts {
        [proc, pid, root, inner @ ..]
            if proc == "proc"
                && root == "root"
                && !inner.is_empty()
                && pid.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            (format!("/proc/{pid}/root"), inner)
        }
        parts => (String::new(), parts),
    };
    match inner.first().map(String::as_str) {
        Some("proc") => Err(refuse(format!(
            "{asked} is below /proc, which can expose Secret values. Only paths below /proc/<pid>/root can be copied."
        ))),
        Some("sys" | "dev") => Err(refuse(format!(
            "{asked} is below /sys or /dev, which cannot be copied."
        ))),
        _ => Ok((root, inner)),
    }
}

/// What a path is followed for. In the file system of another process, this decides where an absolute
/// link starts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Follow {
    /// A download. Links start at the root of the program that follows them, as when `cat` opens the
    /// path.
    Read,
    /// An upload, which stays in the container's own root.
    Write,
    /// A mount path. Links start at the root of that process, as when its container was set up.
    Mount,
}

/// Follows every link of `asked`, also the last one.
async fn resolve<E: ContainerExec>(
    exec: &E,
    asked: &str,
    follow: Follow,
) -> Result<Place, AppError> {
    let mut parts = parts(asked);
    for _ in 0..=MAX_LINKS {
        let (root, inner) = place(&parts, asked, follow)?;
        let Some(link) = first_link(exec, &root, inner, follow).await? else {
            return Ok(Place {
                path: format!("/{}", inner.join("/")),
                root,
            });
        };
        let target = read_link(exec, &format!("{root}/{}", inner[..=link].join("/")))
            .await?
            .ok_or_else(|| unresolved(exec, asked))?;
        let depth = parts.len() - inner.len();
        let (mut next, floor) = match (target.starts_with('/'), follow) {
            (true, Follow::Read | Follow::Write) => (Vec::new(), 0),
            (true, Follow::Mount) => (parts[..depth].to_vec(), depth),
            (false, _) => (parts[..depth + link].to_vec(), depth),
        };
        let mut named = false;
        for part in target.split('/').filter(|part| !matches!(*part, "" | ".")) {
            if part != ".." {
                named = true;
                next.push(part.to_owned());
            } else if next.len() <= floor && follow == Follow::Mount {
                // `/..` is `/`.
            } else if named || next.len() <= floor && floor > 0 {
                // What `..` means after a name depends on that name, and above the root of another
                // process it leaves what can be checked.
                return Err(unresolved(exec, asked));
            } else {
                next.pop();
            }
        }
        next.extend_from_slice(&inner[link + 1..]);
        parts = next;
    }
    Err(unresolved(exec, asked))
}

fn unresolved<E: ContainerExec>(exec: &E, asked: &str) -> AppError {
    refuse(format!(
        "Container {} could not say where {asked} leads, so it is not copied.",
        exec.container()
    ))
}

fn parts(path: &str) -> Vec<String> {
    path.split('/')
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}

async fn first_link<E: ContainerExec>(
    exec: &E,
    root: &str,
    inner: &[String],
    follow: Follow,
) -> Result<Option<usize>, AppError> {
    let prefixes: Vec<_> = (1..=inner.len())
        .map(|length| format!("{root}/{}", inner[..length].join("/")))
        .collect();
    // The kernel would look behind an absolute link in the wrong root, so stop at each one.
    let size = if follow == Follow::Mount && !root.is_empty() {
        1
    } else {
        STAT_BATCH
    };
    for (batch, paths) in prefixes.chunks(size).enumerate() {
        let found = stat_all(exec, paths).await?;
        if let Some(link) = found
            .iter()
            .position(|file| file.kind() == ContainerFileKind::Symlink)
        {
            return Ok(Some(batch * size + link));
        }
    }
    Ok(None)
}

/// `None` when the container gives no usable answer.
async fn read_link<E: ContainerExec>(exec: &E, path: &str) -> Result<Option<String>, AppError> {
    let output = run(exec, &["readlink", "--", path], 8192).await?;
    if output.exit != Exit::Success || output.cut {
        return Ok(None);
    }
    Ok(String::from_utf8(output.stdout)
        .ok()
        .and_then(|text| text.strip_suffix('\n').map(str::to_owned))
        .filter(|target| !target.is_empty() && !target.contains(char::is_control)))
}
