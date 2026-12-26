//! Labels and texts of debug containers, without any state. `debug.md` names them for both clients.

use kubecove_lib::models::{
    AppError, AppErrorKind, DebugContainerPhase, DebugContainerPreview, DebugContainerState,
    DebugContainerStatus, DebugPodPresence, DebugPodTarget, DebugProfile, DebugShell,
};

pub(super) const SHELLS: &[DebugShell] = &[DebugShell::Sh, DebugShell::Bash];
pub(super) const PROFILES: [DebugProfile; 3] = [
    DebugProfile::General,
    DebugProfile::Baseline,
    DebugProfile::Restricted,
];
pub(super) const UNCONFIRMED: &str = "The answer from Kubernetes was lost, so the container may or may not be in the Pod. KubeCove does not send it again. Check the Pod before you start a new review.";

pub(super) fn shell_path(shell: DebugShell) -> &'static str {
    match shell {
        DebugShell::Sh => "/bin/sh",
        DebugShell::Bash => "/bin/bash",
    }
}

pub(super) fn profile_label(profile: DebugProfile) -> &'static str {
    match profile {
        DebugProfile::General => "General",
        DebugProfile::Baseline => "Baseline",
        DebugProfile::Restricted => "Restricted",
    }
}

pub(super) fn profile_help(profile: DebugProfile) -> &'static str {
    match profile {
        DebugProfile::General => "Adds SYS_PTRACE, for tracing processes of the target container.",
        DebugProfile::Baseline => "Adds no security settings of its own.",
        DebugProfile::Restricted => {
            "Meets the restricted Pod Security Standard and does not run as root."
        }
    }
}

/// Rust starts a refusal with these words when it sent no write. Any other error leaves the
/// result open.
pub(super) fn nothing_written(error: &AppError) -> bool {
    error.message.starts_with("Nothing was written.")
}

/// What an error says that came without a result. Rust knows a review that was already used.
pub(super) fn lost_answer(error: AppError) -> String {
    if error.kind == AppErrorKind::ConfirmationRequired {
        error.message
    } else {
        UNCONFIRMED.to_owned()
    }
}

/// Why no review can start.
pub(super) fn blocked(state: &DebugContainerState) -> Option<&str> {
    if state.available {
        return None;
    }
    let denied = state.permissions.iter().find(|item| !item.allowed);
    Some(
        state
            .blocked_reason
            .as_deref()
            .or(denied.map(|item| item.reason.as_str()))
            .unwrap_or("This Pod cannot get a debug container."),
    )
}

pub(super) fn status_text(status: &DebugContainerStatus) -> String {
    match status.phase {
        DebugContainerPhase::Pending => "Pending".to_owned(),
        DebugContainerPhase::Waiting => status.reason.clone().unwrap_or_else(|| "Waiting".into()),
        DebugContainerPhase::Running => "Running".to_owned(),
        DebugContainerPhase::Terminated => status
            .exit_code
            .map_or_else(|| "Ended".into(), |code| format!("Exited with code {code}")),
    }
}

pub(super) fn starting(status: &DebugContainerStatus) -> bool {
    matches!(
        status.phase,
        DebugContainerPhase::Pending | DebugContainerPhase::Waiting
    )
}

pub(super) fn missing_text(container: &str) -> String {
    format!(
        "The Pod does not have {container}. A request that is still on its way can add it later."
    )
}

/// The image, and whose processes the container sees when they are not only its own.
pub(super) fn container_facts(status: &DebugContainerStatus, host_processes: bool) -> String {
    let image = &status.image;
    if host_processes {
        return format!("{image} · sees every process on the Node");
    }
    match &status.target_container {
        Some(target) => format!("{image} · sees the processes of {target}"),
        None => image.clone(),
    }
}

/// Why nothing in the section can act on the Pod anymore.
pub(super) fn presence_text(presence: DebugPodPresence) -> Option<&'static str> {
    match presence {
        DebugPodPresence::Current => None,
        DebugPodPresence::Replaced => {
            Some("The Pod was replaced. Open the new Pod to add a debug container.")
        }
        DebugPodPresence::Gone => Some("This Pod no longer exists."),
    }
}

pub(super) fn review_title(target: &DebugPodTarget) -> String {
    format!(
        "Review debug container for Pod {}/{}",
        target.namespace, target.pod_name
    )
}

/// One group of the review.
pub(super) struct Section {
    pub(super) title: &'static str,
    pub(super) lines: Vec<String>,
    pub(super) caution: bool,
}

pub(super) fn sections(preview: &DebugContainerPreview) -> Vec<Section> {
    let mut security = vec![format!("Profile: {}", profile_label(preview.profile))];
    security.extend(
        preview
            .security
            .iter()
            .map(|item| format!("{}: {}", item.field, item.value)),
    );
    let section = |title, lines, caution| Section {
        title,
        lines,
        caution,
    };
    let mut sections = vec![
        section(
            "Container",
            vec![
                format!("Name: {}", preview.container),
                format!("Image: {}", preview.image),
                format!("Command: {}", preview.command.join(" ")),
                format!("Process namespace: {}", preview.process_namespace),
            ],
            false,
        ),
        section("Security", security, false),
        section(
            "Changed by admission",
            preview.admission_changes.clone(),
            true,
        ),
        section("Before you confirm", preview.warnings.clone(), true),
        section(
            "Permissions",
            preview
                .permissions
                .iter()
                .map(|item| format!("{}: {}", item.required_permission, item.reason))
                .collect(),
            false,
        ),
    ];
    sections.retain(|section| !section.lines.is_empty());
    sections
}

#[cfg(test)]
mod tests {
    use super::{blocked, lost_answer, nothing_written, status_text};
    use kubecove_lib::models::{AppError, AppErrorKind, DebugContainerState, DebugContainerStatus};
    use serde_json::json;

    fn state(blocked: Option<&str>, allowed: bool) -> DebugContainerState {
        let mut state = json!({
            "target": { "clusterContext": "dev", "namespace": "shop", "podName": "api", "podUid": "uid-1" },
            "available": false,
            "permissions": [
                { "allowed": true, "reason": "Allowed", "requiredPermission": "create pods/attach" },
                { "allowed": allowed, "reason": "Kubernetes denied patch pods/ephemeralcontainers.", "requiredPermission": "patch pods/ephemeralcontainers" },
            ],
            "images": [], "targetContainers": [], "sharesProcessNamespace": false, "debugContainers": [],
        });
        if let Some(reason) = blocked {
            state["blockedReason"] = json!(reason);
        }
        serde_json::from_value(state).unwrap()
    }

    // Failure mode: Review is disabled and nothing says why.
    #[test]
    fn an_unavailable_pod_always_has_a_reason() {
        for (state, reason) in [
            (state(Some("Mirror Pod."), false), "Mirror Pod."),
            (
                state(None, false),
                "Kubernetes denied patch pods/ephemeralcontainers.",
            ),
            (state(None, true), "This Pod cannot get a debug container."),
        ] {
            assert_eq!(blocked(&state), Some(reason));
        }
    }

    // Failure mode: a lost answer reads as a refusal, which invites a second write.
    #[test]
    fn only_a_refusal_before_the_write_says_that_nothing_was_written() {
        let error = |message: &str| AppError::new(message, AppErrorKind::Validation);
        assert!(nothing_written(&error(
            "Nothing was written. The Pod changed."
        )));
        assert!(!nothing_written(&error("connection closed")));
        assert!(!nothing_written(&error(
            "The server said: Nothing was written."
        )));
        assert!(lost_answer(error("connection closed")).contains("may or may not be in the Pod"));
        let used = AppError::new("Already submitted.", AppErrorKind::ConfirmationRequired);
        assert_eq!(lost_answer(used), "Already submitted.");
    }

    #[test]
    fn a_status_shows_the_reason_or_exit_code_the_kubelet_gave() {
        let status = |phase: &str, reason: Option<&str>, code: Option<i32>| {
            let status: DebugContainerStatus = serde_json::from_value(json!({
                "name": "debug", "image": "busybox", "phase": phase, "reason": reason,
                "failing": false, "exitCode": code, "attachable": false,
            }))
            .unwrap();
            status_text(&status)
        };
        assert_eq!(
            status("waiting", Some("ErrImagePull"), None),
            "ErrImagePull"
        );
        assert_eq!(status("waiting", None, None), "Waiting");
        assert_eq!(
            status("terminated", Some("Error"), Some(137)),
            "Exited with code 137"
        );
        assert_eq!(status("terminated", None, None), "Ended");
    }
}
