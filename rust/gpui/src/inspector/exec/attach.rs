//! Dock tabs that join the shell of a debug container (ADR 0048) instead of starting a command.
//! Such a tab has no command, and closing it leaves the shell running.
use super::super::{
    Inspector,
    controls::{Variant, button},
    delivery_trace::opened_uid,
    detail::{Detail, DetailTab},
};
use super::pod_state::{PodState, PodTarget};
use super::state::ExecTab;
use crate::backend::{Backend, ExecStream, Read};
use crate::targets::TestSupportExt;
use crate::{theme::Tokens, ui};
use gpui_kit::{AnyElement, Context, Window, div, prelude::*, px};
use kubecove_lib::models::{
    DebugAttachRequest, DebugPodTarget, PodExecSessionRequest, PodExecTerminalSize,
};

pub(super) const DETACH_NOTE: &str = "Closing this tab detaches. Type exit to end the shell. Press Enter if you do not see a prompt.";
const NO_SHELL: &str =
    "This container does not have that shell. A debug container brings its own shell.";

/// What a tab sends once its first layout sized the terminal.
pub(super) enum ExecStart {
    Exec(PodExecSessionRequest),
    Attach(DebugAttachRequest),
}

impl ExecStart {
    pub(super) fn attach(
        pod: &PodTarget,
        container: &str,
        terminal_size: PodExecTerminalSize,
        kubeconfig_env_var: Option<String>,
    ) -> Self {
        Self::Attach(DebugAttachRequest {
            target: DebugPodTarget {
                cluster_context: pod.resource.cluster.clone(),
                namespace: pod.resource.namespace.clone().unwrap_or_default(),
                pod_name: pod.resource.name.clone(),
                pod_uid: pod.uid.clone().unwrap_or_default(),
            },
            container: container.to_owned(),
            terminal_size,
            kubeconfig_env_var,
        })
    }

    pub(super) fn resize(&mut self, size: PodExecTerminalSize) {
        match self {
            Self::Exec(request) => request.terminal_size = size,
            Self::Attach(request) => request.terminal_size = size,
        }
    }

    pub(super) fn open(self, backend: &dyn Backend) -> Read<ExecStream> {
        match self {
            Self::Exec(request) => backend.exec(request),
            Self::Attach(request) => backend.attach_debug_container(request),
        }
    }
}

/// Whether `message` says that the container runtime did not find the shell in `command`. The
/// runtimes only say so in their text.
pub(super) fn missing_shell(command: &[String], message: &str) -> bool {
    let Some(program) = command.first() else {
        return false;
    };
    let shell = matches!(
        program.rsplit('/').next(),
        Some("sh" | "bash" | "ash" | "dash" | "zsh")
    );
    shell
        && message.contains(&format!("\"{program}\""))
        && (message.contains("no such file or directory")
            || message.contains("executable file not found"))
}

impl ExecTab {
    /// Joined to a shell that ran before, instead of starting one.
    pub(super) fn attached(&self) -> bool {
        self.command.is_empty()
    }

    /// Such as `/bin/sh in app`.
    pub(super) fn activity(&self) -> String {
        if self.attached() {
            format!("Attached to {}", self.container)
        } else {
            format!("{} in {}", self.command.join(" "), self.container)
        }
    }
}

impl Inspector {
    /// Opens the shell of a debug container of the open Pod, or shows the tab that already has it.
    pub(in crate::inspector) fn start_debug_attach(
        &mut self,
        container: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Detail::Ready(detail) = &self.detail else {
            return;
        };
        let pod = PodTarget {
            resource: detail.data.summary.clone(),
            uid: opened_uid(detail),
        };
        let open = self.exec.tabs.iter().find(|tab| {
            tab.attached()
                && tab.blocks_leave()
                && tab.container == container
                && tab.target.uid == pod.uid
        });
        if let Some(key) = open.map(|tab| tab.key) {
            self.show_dock_tab(key, cx);
            self.exec.focus_terminal(window, cx);
            return;
        }
        self.open_exec_tab(pod, container, Vec::new(), window, cx);
    }

    /// The end of an attached terminal can be the end of its shell.
    pub(super) fn attached_shell_ended(&mut self, key: usize, cx: &mut Context<Self>) {
        let uid = self
            .exec
            .tabs
            .iter()
            .find(|tab| tab.key == key && tab.attached())
            .and_then(|tab| tab.target.uid.clone());
        if let Some(uid) = uid {
            self.debug_attach_ended(&uid, cx);
        }
    }

    /// One line above a terminal whose container has no shell.
    pub(super) fn missing_shell_offer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tab = self.exec.active().filter(|tab| {
            tab.no_shell && !matches!(tab.pod_state, Some(PodState::Replaced | PodState::Gone))
        })?;
        let key = tab.key;
        Some(
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .py(px(6.))
                .border_b_1()
                .border_color(Tokens::border())
                .child(
                    ui::muted(ui::xs(NO_SHELL))
                        .id("exec-no-shell")
                        .test_support()
                        .role(gpui_kit::Role::Status)
                        .aria_label(NO_SHELL),
                )
                .child(
                    button(Variant::Outline, 24., false)
                        .id("exec-debug-container")
                        .test_support()
                        .role(gpui_kit::Role::Button)
                        .aria_label("Debug container…")
                        .child("Debug container…")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.offer_debug_container(key, window, cx);
                        })),
                )
                .into_any_element(),
        )
    }

    /// Opens the form when the terminal's Pod is the open one, and otherwise its Exec tab.
    fn offer_debug_container(&mut self, key: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.exec.tabs.iter().find(|tab| tab.key == key) else {
            return;
        };
        let target = tab.target.clone();
        let open = matches!(&self.detail, Detail::Ready(detail)
            if target.uid.is_some() && opened_uid(detail) == target.uid);
        if open {
            self.set_tab(DetailTab::Details, window, cx);
            self.open_debug_form(window, cx);
        } else {
            self.open_resource_on(target.resource, Some(DetailTab::Exec), window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::missing_shell;

    // Failure mode: a missing file that a script reports reads as a container without a shell.
    #[test]
    fn only_a_shell_the_runtime_did_not_find_counts_as_missing() {
        let command = |program: &str| vec![program.to_owned()];
        let runc = r#"OCI runtime exec failed: exec failed: unable to start container process: exec: "/bin/sh": stat /bin/sh: no such file or directory: unknown"#;
        let path =
            r#"failed to start exec: exec: "sh": executable file not found in $PATH: unknown"#;
        assert!(missing_shell(&command("/bin/sh"), runc));
        assert!(missing_shell(&command("sh"), path));
        assert!(!missing_shell(&command("/bin/bash"), runc));
        assert!(!missing_shell(&command("/usr/bin/env"), runc));
        assert!(!missing_shell(&[], runc));
        assert!(!missing_shell(
            &command("/bin/sh"),
            "command terminated with exit code 1"
        ));
    }
}
