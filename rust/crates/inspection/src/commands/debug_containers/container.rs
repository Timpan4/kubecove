//! The one container that a review adds. Everything but the image and four choices is fixed here.
use super::target;
use crate::models::{
    AppError, AppErrorKind, DebugContainerRequest, DebugImage, DebugPodTarget, DebugProfile,
    DebugShell,
};
use k8s_openapi::api::core::v1::{
    Capabilities, EphemeralContainer, Pod, SeccompProfile, SecurityContext,
};
use serde_json::{Value, json};
use uuid::Uuid;

/// The user that distroless images call `nonroot`, for a target that declares none.
const NONROOT_USER: i64 = 65532;
const MAX_IMAGE_LENGTH: usize = 512;

/// Pinned releases, reviewed by hand. The cluster pulls them, never `KubeCove`.
const IMAGES: [(&str, &str, &[DebugShell]); 3] = [
    (
        "docker.io/library/busybox:1.38.0",
        "Small set of basic tools",
        &[DebugShell::Sh],
    ),
    (
        "docker.io/library/alpine:3.25.1",
        "Basic tools and a package manager",
        &[DebugShell::Sh],
    ),
    (
        "docker.io/nicolaka/netshoot:v0.17",
        "Network troubleshooting tools",
        &[DebugShell::Bash, DebugShell::Sh],
    ),
];

pub(super) fn images() -> Vec<DebugImage> {
    IMAGES
        .iter()
        .map(|(reference, purpose, shells)| DebugImage {
            reference: (*reference).into(),
            purpose: (*purpose).into(),
            shells: shells.to_vec(),
        })
        .collect()
}

pub(super) fn is_vetted(image: &str) -> bool {
    IMAGES.iter().any(|(reference, ..)| *reference == image)
}

fn shell_path(shell: DebugShell) -> &'static str {
    match shell {
        DebugShell::Sh => "/bin/sh",
        DebugShell::Bash => "/bin/bash",
    }
}

pub(super) fn validate_image(image: &str, shell: DebugShell) -> Result<(), AppError> {
    if !is_image_reference(image) {
        return Err(AppError::new(
            "Enter an image reference such as registry.example.com/tools/debug:1.0.",
            AppErrorKind::Validation,
        ));
    }
    let lacks_shell = IMAGES
        .iter()
        .any(|(reference, _, shells)| *reference == image && !shells.contains(&shell));
    if lacks_shell {
        return Err(AppError::new(
            format!("{image} has no {}.", shell_path(shell)),
            AppErrorKind::Validation,
        ));
    }
    Ok(())
}

/// `[host[:port]/]path[:tag][@sha256:digest]`. An `@` starts only a digest, so credentials in a
/// reference are refused instead of being written into the Pod.
fn is_image_reference(image: &str) -> bool {
    if image.len() > MAX_IMAGE_LENGTH {
        return false;
    }
    let (name, digest) = match image.split_once('@') {
        Some((name, digest)) => (name, Some(digest)),
        None => (image, None),
    };
    let digest_is_valid = digest.is_none_or(|digest| {
        digest.strip_prefix("sha256:").is_some_and(|hex| {
            hex.len() == 64
                && hex
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
    });
    let (path, tag) = split_tag(name);
    let tag_is_valid = tag.is_none_or(|tag| {
        (1..=128).contains(&tag.len())
            && !tag.starts_with(['.', '-'])
            && tag
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    });
    let mut segments = path.split('/');
    let first = segments.next().unwrap_or_default();
    let mut rest = segments.peekable();
    let first_is_valid = if rest.peek().is_some() {
        is_registry_host(first) || is_path_segment(first)
    } else {
        is_path_segment(first)
    };
    digest_is_valid && tag_is_valid && first_is_valid && rest.all(is_path_segment)
}

/// A colon before the last slash belongs to the registry's port.
fn split_tag(name: &str) -> (&str, Option<&str>) {
    match name.rsplit_once(':') {
        Some((path, tag)) if !tag.contains('/') => (path, Some(tag)),
        _ => (name, None),
    }
}

fn is_registry_host(value: &str) -> bool {
    let (host, port) = match value.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (value, None),
    };
    port.is_none_or(|port| port.parse::<u16>().is_ok())
        && host.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

fn is_path_segment(value: &str) -> bool {
    let edge = |byte: Option<u8>| {
        byte.is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    };
    edge(value.bytes().next())
        && edge(value.bytes().last())
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"._-".contains(&byte)
        })
}

/// Whether a later pull of the same reference can bring other content.
pub(super) fn is_floating(image: &str) -> bool {
    !image.contains('@') && split_tag(image).1.is_none_or(|tag| tag == "latest")
}

pub(super) fn build(
    request: &DebugContainerRequest,
    pod: &Pod,
) -> Result<EphemeralContainer, AppError> {
    if let Some(name) = &request.target_container
        && !target::containers(pod)
            .iter()
            .any(|container| container.name == *name)
    {
        return Err(AppError::new(
            format!("The Pod has no container {name} to share processes with."),
            AppErrorKind::Validation,
        ));
    }
    Ok(EphemeralContainer {
        name: unused_name(pod),
        image: Some(request.image.clone()),
        command: Some(vec![shell_path(request.shell).into()]),
        // `stdinOnce` stays off, so the shell outlives a lost connection.
        stdin: Some(true),
        tty: Some(true),
        target_container_name: request.target_container.clone(),
        security_context: security_context(request, pod),
        ..EphemeralContainer::default()
    })
}

/// Container names are unique across every container list of a Pod.
fn unused_name(pod: &Pod) -> String {
    let spec = pod.spec.as_ref();
    loop {
        let id = Uuid::new_v4().simple().to_string();
        let name = format!("kubecove-debug-{}", &id[..5]);
        let taken = spec.is_some_and(|spec| {
            spec.containers
                .iter()
                .chain(spec.init_containers.iter().flatten())
                .map(|container| &container.name)
                .chain(
                    spec.ephemeral_containers
                        .iter()
                        .flatten()
                        .map(|container| &container.name),
                )
                .any(|existing| *existing == name)
        });
        if !taken {
            return name;
        }
    }
}

fn security_context(request: &DebugContainerRequest, pod: &Pod) -> Option<SecurityContext> {
    match request.profile {
        DebugProfile::Baseline => None,
        DebugProfile::General => Some(SecurityContext {
            capabilities: Some(Capabilities {
                add: Some(vec!["SYS_PTRACE".into()]),
                drop: None,
            }),
            ..SecurityContext::default()
        }),
        DebugProfile::Restricted => Some(SecurityContext {
            allow_privilege_escalation: Some(false),
            capabilities: Some(Capabilities {
                add: None,
                drop: Some(vec!["ALL".into()]),
            }),
            run_as_non_root: Some(true),
            run_as_user: Some(
                target_user(pod, request.target_container.as_deref()).unwrap_or(NONROOT_USER),
            ),
            seccomp_profile: Some(SeccompProfile {
                localhost_profile: None,
                type_: "RuntimeDefault".into(),
            }),
            ..SecurityContext::default()
        }),
    }
}

/// The user that the target declares, because only the same user can look into its processes.
/// Root is left out.
fn target_user(pod: &Pod, name: Option<&str>) -> Option<i64> {
    let spec = pod.spec.as_ref()?;
    let own = name.and_then(|name| {
        spec.containers
            .iter()
            .chain(spec.init_containers.iter().flatten())
            .find(|container| container.name == name)?
            .security_context
            .as_ref()?
            .run_as_user
    });
    own.or_else(|| spec.security_context.as_ref()?.run_as_user)
        .filter(|user| *user > 0)
}

/// A strategic merge patch, in which `name` is the key of the container list. The UID and the
/// resourceVersion make the API server refuse any other Pod or a changed one.
pub(super) fn patch(
    container: &EphemeralContainer,
    target: &DebugPodTarget,
    resource_version: &str,
) -> Value {
    json!({
        "metadata": { "uid": target.pod_uid, "resourceVersion": resource_version },
        "spec": { "ephemeralContainers": [container] },
    })
}

pub(super) fn from_patch(patch: &Value) -> Result<EphemeralContainer, AppError> {
    serde_json::from_value(patch["spec"]["ephemeralContainers"][0].clone())
        .map_err(|error| AppError::new(error.to_string(), AppErrorKind::Serialization))
}

pub(super) fn value(container: &EphemeralContainer) -> Result<Value, AppError> {
    serde_json::to_value(container)
        .map_err(|error| AppError::new(error.to_string(), AppErrorKind::Serialization))
}

/// The container as the dry run returned it. Admission may change its image or security, which the
/// review shows. It may not change what runs, where it runs or anything else in the Pod's list.
pub(super) fn admitted(
    before: &Pod,
    after: &Pod,
    requested: &EphemeralContainer,
) -> Result<EphemeralContainer, AppError> {
    let (added, others): (Vec<_>, Vec<_>) = ephemeral(after)
        .iter()
        .partition(|container| container.name == requested.name);
    let unchanged =
        after.metadata.uid == before.metadata.uid && others.into_iter().eq(ephemeral(before));
    let [added] = added.as_slice() else {
        return Err(unexpected("did not return the container"));
    };
    if !unchanged {
        return Err(unexpected("changed other debug containers"));
    }
    if added.command != requested.command
        || added.args.as_ref().is_some_and(|args| !args.is_empty())
        || added.target_container_name != requested.target_container_name
        || added.stdin != requested.stdin
        || added.tty != requested.tty
    {
        return Err(unexpected("changed what the container runs"));
    }
    Ok((*added).clone())
}

fn ephemeral(pod: &Pod) -> &[EphemeralContainer] {
    pod.spec
        .as_ref()
        .and_then(|spec| spec.ephemeral_containers.as_deref())
        .unwrap_or_default()
}

fn unexpected(what: &str) -> AppError {
    AppError::new(
        format!("The server dry run {what}, so KubeCove does not add it."),
        AppErrorKind::AdmissionDenied,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // Failure mode: a typed reference carries credentials, options or whitespace into the Pod.
    #[test]
    fn only_plain_image_references_are_accepted() {
        let digest = "a".repeat(64);
        for image in [
            "busybox",
            "busybox:1.38",
            "tools/debug",
            "localhost:5000/tools/debug:v1_2.3-x",
            "registry.example.com/a/b/c",
            &format!("registry.example.com:443/a@sha256:{digest}"),
            &format!("registry.example.com/a:1@sha256:{digest}"),
        ] {
            assert!(is_image_reference(image), "{image}");
        }
        for image in [
            "",
            " busybox",
            "busybox 1",
            "busybox\n",
            "Busybox",
            "busybox:",
            "busybox:-1",
            "https://registry.example.com/a",
            "user:secret@registry.example.com/a",
            "user@registry.example.com/a",
            "registry.example.com//a",
            "registry.example.com:port/a",
            "../a",
            "a/",
            "--privileged",
            "busybox@sha256:abc",
            &"a".repeat(MAX_IMAGE_LENGTH + 1),
        ] {
            assert!(!is_image_reference(image), "{image}");
        }
    }

    #[test]
    fn a_registry_port_is_not_a_version() {
        for (image, floating) in [
            ("localhost:5000/debug", true),
            ("debug:latest", true),
            ("localhost:5000/debug:1.0", false),
            ("debug@sha256:abc", false),
        ] {
            assert_eq!(is_floating(image), floating, "{image}");
        }
    }

    #[test]
    fn every_vetted_image_is_pinned_and_valid() {
        for (reference, _, shells) in IMAGES {
            assert!(!is_floating(reference), "{reference}");
            for shell in shells {
                validate_image(reference, *shell).expect("vetted image");
            }
        }
        validate_image(IMAGES[0].0, DebugShell::Bash).expect_err("busybox has no bash");
    }
}
