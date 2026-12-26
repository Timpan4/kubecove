//! What one transfer will do. Nothing is copied or written here.
use super::exec::{ContainerExec, Exit, is_sha256, missing, run};
use super::listing::{FileStat, not_found, stat};
use super::path::{as_directory, is_within, local_name, normalize, split};
use super::secrets;
use crate::commands::helpers::{validate_namespace, validate_path_segment};
use crate::models::{
    AppError, AppErrorKind, ContainerFileKind, ContainerFileTarget, ContainerTransferDirection,
    ContainerTransferRequest, ContainerTransferReview, ContainerUploadSource,
    MAX_CONTAINER_TRANSFER_BYTES,
};
use k8s_openapi::api::core::v1::{Pod, SecurityContext, Volume, VolumeMount};

fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(message, AppErrorKind::Validation)
}

pub(super) fn check_request(target: &ContainerFileTarget) -> Result<(), AppError> {
    if target.cluster_context.is_empty() || target.pod_uid.is_empty() {
        return Err(invalid("The container's cluster and Pod UID are required."));
    }
    validate_namespace(Some(&target.namespace))?;
    validate_path_segment(&target.pod_name, "Pod name")?;
    validate_path_segment(&target.container, "container name")
}

/// Private snapshot bound to the review ID and the selected Pod and container run.
#[derive(Debug, PartialEq)]
pub(super) struct UploadTarget {
    pub(super) directory: String,
    // Staging changes the directory's size and modification time.
    pub(super) directory_id: (u64, u64),
    pub(super) mount: Option<(String, String)>,
    pub(super) existing: Option<FileStat>,
}

pub(super) async fn upload_target<E: ContainerExec>(
    exec: &E,
    pod: &Pod,
    path: &str,
) -> Result<(UploadTarget, String), AppError> {
    let (parent, name) =
        split(path).ok_or_else(|| invalid("Enter the full path of the new file."))?;
    let directory = secrets::upload_directory(exec, parent).await?;
    let mounts = Mounts::of(exec, pod, path).await?;
    let warning = mounts.writable(&directory, path)?;
    let mount = mounts
        .at(&directory)
        .map(|(_, mount, _)| (mount.name.clone(), mount.mount_path.clone()));
    let destination = format!("{}/{name}", directory.trim_end_matches('/'));
    if destination.contains("{}") {
        return Err(invalid("Cannot safely move a path containing {}."));
    }
    let parent_stat = stat(exec, &directory)
        .await?
        .filter(|file| file.kind() == ContainerFileKind::Directory)
        .ok_or_else(|| not_found(&directory, exec.container()))?;
    let existing = stat(exec, &destination).await?;
    Ok((
        UploadTarget {
            directory,
            directory_id: (parent_stat.device, parent_stat.inode),
            mount,
            existing,
        },
        warning,
    ))
}

pub(super) async fn describe<E: ContainerExec>(
    exec: &E,
    pod: &Pod,
    request: &ContainerTransferRequest,
) -> Result<(ContainerTransferReview, Option<UploadTarget>), AppError> {
    let path = normalize(&request.path)?;
    match (request.direction, &request.source) {
        (ContainerTransferDirection::Upload, Some(source)) => {
            upload(exec, pod, request, source, path).await
        }
        (ContainerTransferDirection::Upload, None) => Err(invalid("Pick a file to upload.")),
        (ContainerTransferDirection::Download, None) => download(exec, pod, request, path).await,
        (ContainerTransferDirection::Download, Some(_)) => {
            Err(invalid("A download takes no local file."))
        }
    }
}

async fn download<E: ContainerExec>(
    exec: &E,
    pod: &Pod,
    request: &ContainerTransferRequest,
    path: String,
) -> Result<(ContainerTransferReview, Option<UploadTarget>), AppError> {
    let container = exec.container();
    let Some((_, name)) = split(&path) else {
        return Err(invalid(secrets::ROOT_REFUSED));
    };
    secrets::check(exec, pod, &path).await?;
    let found = stat(exec, &path)
        .await?
        .ok_or_else(|| not_found(&path, container))?;
    let archive = match found.kind() {
        ContainerFileKind::File => false,
        ContainerFileKind::Directory => true,
        ContainerFileKind::Symlink => {
            return Err(invalid(format!(
                "{path} is a symbolic link. Open its target instead."
            )));
        }
        _ => {
            return Err(invalid(format!(
                "{path} is a device, socket or pipe, so it cannot be copied."
            )));
        }
    };
    if !archive && found.size > MAX_CONTAINER_TRANSFER_BYTES {
        return Err(invalid(format!("{path} is larger than the 512 MiB limit.")));
    }
    if archive {
        need(exec, "tar").await?;
    }
    let review = ContainerTransferReview {
        review_id: None,
        target: request.target.clone(),
        direction: request.direction,
        archive,
        file_name: local_name(&if archive {
            format!("{name}.tar")
        } else {
            name.to_owned()
        }),
        size: (!archive).then_some(found.size),
        sha256: None,
        existing: None,
        overwrite: false,
        max_bytes: MAX_CONTAINER_TRANSFER_BYTES,
        effect: if archive {
            format!(
                "Copy {path} and everything below it from container {container} to this computer as one tar archive. KubeCove does not unpack it."
            )
        } else {
            format!(
                "Copy {path} from container {container} to this computer. Nothing changes in the container."
            )
        },
        warnings: Vec::new(),
        path,
    };
    Ok((review, None))
}

async fn upload<E: ContainerExec>(
    exec: &E,
    pod: &Pod,
    request: &ContainerTransferRequest,
    source: &ContainerUploadSource,
    path: String,
) -> Result<(ContainerTransferReview, Option<UploadTarget>), AppError> {
    let container = exec.container();
    let file_name = &source.file_name;
    if file_name.is_empty()
        || file_name.len() > 255
        || file_name.contains(char::is_control)
        || !is_sha256(&source.sha256)
    {
        return Err(invalid("The picked file's name or SHA-256 is invalid."));
    }
    if source.size > MAX_CONTAINER_TRANSFER_BYTES {
        return Err(invalid(format!(
            "{file_name} is larger than the 512 MiB limit."
        )));
    }
    let Some((parent, name)) = split(&path) else {
        return Err(invalid("Enter the full path of the new file."));
    };
    for tool in ["tar", "mv", "rm", "find"] {
        need(exec, tool).await?;
    }
    let directory = stat(exec, &as_directory(parent)).await?;
    if directory.is_none_or(|parent| parent.kind() != ContainerFileKind::Directory) {
        return Err(not_found(parent, container));
    }
    let (target, warning) = upload_target(exec, pod, &path).await?;
    let existing = target.existing;
    if existing.is_some_and(|file| file.kind() != ContainerFileKind::File) {
        return Err(invalid(format!(
            "{path} is not a regular file, so it cannot be replaced."
        )));
    }
    let mut warnings = vec![warning];
    if existing.is_some() {
        warnings.push("The new file keeps the old file's mode, but not its owner.".into());
    }
    let review = ContainerTransferReview {
        review_id: None,
        target: request.target.clone(),
        direction: request.direction,
        archive: false,
        file_name: file_name.clone(),
        size: Some(source.size),
        sha256: Some(source.sha256.clone()),
        existing: existing.map(|file| file.entry(name)),
        overwrite: request.overwrite,
        max_bytes: MAX_CONTAINER_TRANSFER_BYTES,
        effect: if existing.is_some() {
            format!("Replace {path} in container {container} with {file_name}.")
        } else {
            format!("Write {file_name} to {path} in container {container}.")
        },
        warnings,
        path,
    };
    Ok((review, Some(target)))
}

/// Finds out now, not halfway through a copy, that the container lacks a tool.
async fn need<E: ContainerExec>(exec: &E, tool: &str) -> Result<(), AppError> {
    let output = run(exec, &[tool, "--help"], 64 * 1024).await?;
    if output.exit == Exit::Missing {
        return Err(missing(exec.container(), tool));
    }
    Ok(())
}

/// Most images link `/var/run` to `/run`, and many manifests mount below the link.
pub(super) fn without_run_link(path: &str) -> String {
    path.strip_prefix("/var/run")
        .filter(|rest| rest.is_empty() || rest.starts_with('/'))
        .map_or_else(|| path.to_owned(), |rest| format!("/run{rest}"))
}

/// Every container of the Pod with its mounts, also init and ephemeral ones.
pub(super) fn containers(
    pod: &Pod,
) -> impl Iterator<Item = (&str, &[VolumeMount], Option<&SecurityContext>)> {
    pod.spec.iter().flat_map(|spec| {
        let ordinary = spec
            .containers
            .iter()
            .chain(spec.init_containers.iter().flatten())
            .map(|item| (&item.name, &item.volume_mounts, &item.security_context));
        let ephemeral = spec
            .ephemeral_containers
            .iter()
            .flatten()
            .map(|item| (&item.name, &item.volume_mounts, &item.security_context));
        ordinary.chain(ephemeral).map(|(name, mounts, security)| {
            (
                name.as_str(),
                mounts.as_deref().unwrap_or_default(),
                security.as_ref(),
            )
        })
    })
}

struct Mounts<'a> {
    container: &'a str,
    mounts: Vec<(String, &'a VolumeMount, Option<&'a Volume>)>,
    read_only_root: bool,
}

impl<'a> Mounts<'a> {
    /// An error when a mount of the container cannot be placed, and so could take the file.
    async fn of<E: ContainerExec>(
        exec: &'a E,
        pod: &'a Pod,
        asked: &str,
    ) -> Result<Self, AppError> {
        let container = exec.container();
        let (_, found, security) = containers(pod)
            .find(|(name, _, _)| *name == container)
            .unwrap_or_default();
        let read_only_root = security
            .and_then(|security| security.read_only_root_filesystem)
            .unwrap_or_default();
        let volumes = pod
            .spec
            .as_ref()
            .and_then(|spec| spec.volumes.as_deref())
            .unwrap_or_default();
        let mut mounts = Vec::new();
        for mount in found {
            let volume = volumes.iter().find(|volume| volume.name == mount.name);
            let paths = secrets::mounted_at(exec, "", &mount.mount_path, asked).await?;
            mounts.extend(paths.into_iter().map(|path| (path, mount, volume)));
        }
        Ok(Self {
            container,
            mounts,
            read_only_root,
        })
    }

    fn at(&self, path: &str) -> Option<&(String, &'a VolumeMount, Option<&'a Volume>)> {
        self.mounts
            .iter()
            .filter(|(mounted, _, _)| is_within(path, mounted))
            .max_by_key(|(mounted, _, _)| mounted.trim_end_matches('/').len())
    }

    /// Says how long a new file lasts, or refuses a place that cannot take one.
    fn writable(&self, directory: &str, path: &str) -> Result<String, AppError> {
        let container = self.container;
        let Some((_, mount, volume)) = self.at(directory) else {
            if self.read_only_root {
                return Err(invalid(format!(
                    "{path} cannot be written: container {container} has a read-only root file system."
                )));
            }
            return Ok(format!(
                "The file is lost when container {container} restarts. To keep the change, make it in the image or its source."
            ));
        };
        let name = &mount.name;
        let generated = volume.is_some_and(|volume| {
            volume.secret.is_some()
                || volume.config_map.is_some()
                || volume.projected.is_some()
                || volume.downward_api.is_some()
        });
        if generated || mount.read_only.unwrap_or_default() {
            return Err(invalid(format!(
                "{path} cannot be written: volume {name} is read-only."
            )));
        }
        Ok(if volume.is_some_and(|volume| volume.empty_dir.is_some()) {
            format!(
                "The file is on emptyDir volume {name}. It is lost when the Pod is deleted or replaced."
            )
        } else if volume.is_some_and(|volume| volume.host_path.is_some()) {
            format!(
                "The file is written to the node, on hostPath volume {name}. It stays there when the Pod is gone, and the node and other Pods can use it."
            )
        } else {
            format!(
                "The file stays on volume {name} after a restart. Other Pods that use the volume can read it."
            )
        })
    }
}
