//! Reviewed ephemeral debug containers (ADR 0048), with the script and texts of
//! `src/lib/tauri-dev-mock-debug-containers.ts`. The Pod, its permissions and the kubelet are
//! scripted, so nothing of the export is needed.
use super::super::*;
use kubecove_lib::models::{
    DebugContainerConfirmation, DebugContainerObservation, DebugContainerPhase,
    DebugContainerPreview, DebugContainerRequest, DebugContainerResult, DebugContainerState,
    DebugContainerStatus, DebugContainerStatusRequest, DebugImage, DebugPermission,
    DebugPodPresence, DebugPodTarget, DebugProfile, DebugSecuritySetting, DebugShell,
    DebugSubmission, DebugTargetContainer,
};

const NAMES: [&str; 3] = [
    "kubecove-debug-7f3a1",
    "kubecove-debug-b20c4",
    "kubecove-debug-e91d8",
];
const PERMISSIONS: [&str; 3] = [
    "patch pods/ephemeralcontainers",
    "create pods/attach",
    "get pods/attach",
];
const NOW: &str = "2026-06-29T10:00:00Z";
const REPLACED: &str = "The Pod was replaced. Open the new Pod to add a debug container.";

#[derive(Default, Deserialize)]
pub struct DebugContainersFixture {
    #[serde(skip)]
    script: Mutex<Script>,
}

#[derive(Clone, Copy, Default)]
enum Kubelet {
    Pending,
    Failing,
    #[default]
    Running,
    Exited,
}

#[derive(Clone, Copy)]
enum Refusal {
    Changed,
    Replaced,
    Denied,
}

#[derive(Clone, Copy, PartialEq)]
enum LostAnswer {
    Stored,
    Missing,
}

#[derive(Default)]
struct Script {
    denied: bool,
    mirror: bool,
    /// The Pod sets `hostPID` and `hostNetwork`.
    host_namespaces: bool,
    replaced: bool,
    admission_refuses: bool,
    /// What the next submission meets, besides an unchanged Pod.
    refusal: Option<Refusal>,
    lost: Option<LostAnswer>,
    kubelet: Kubelet,
    submissions: u64,
    /// Reads of what the Pod allows.
    reads: u64,
    reviews: usize,
    pending: Option<DebugContainerPreview>,
    /// The last review that was submitted.
    used: Option<String>,
    added: Vec<(DebugPodTarget, DebugContainerStatus)>,
}

fn validation(message: impl Into<String>) -> AppError {
    AppError::new(message, AppErrorKind::Validation)
}

fn answer<T: Send + 'static>(result: Result<T, AppError>) -> Read<T> {
    Box::pin(async move { result })
}

fn title(target: &DebugPodTarget) -> String {
    format!("Pod {}/{}", target.namespace, target.pod_name)
}

fn images() -> Vec<DebugImage> {
    let image = |reference: &str, purpose: &str, shells: &[DebugShell]| DebugImage {
        reference: reference.into(),
        purpose: purpose.into(),
        shells: shells.to_vec(),
    };
    vec![
        image(
            "docker.io/library/busybox:1.38.0",
            "Small set of basic tools",
            &[DebugShell::Sh],
        ),
        image(
            "docker.io/library/alpine:3.25.1",
            "Basic tools and a package manager",
            &[DebugShell::Sh],
        ),
        image(
            "docker.io/nicolaka/netshoot:v0.17",
            "Network troubleshooting tools",
            &[DebugShell::Bash, DebugShell::Sh],
        ),
    ]
}

fn security(profile: DebugProfile) -> Vec<DebugSecuritySetting> {
    let settings: &[(&str, &str)] = match profile {
        DebugProfile::General => &[("capabilities.add", "SYS_PTRACE")],
        DebugProfile::Baseline => &[],
        DebugProfile::Restricted => &[
            ("allowPrivilegeEscalation", "false"),
            ("capabilities.drop", "ALL"),
            ("runAsNonRoot", "true"),
            ("runAsUser", "65532"),
            ("seccompProfile.type", "RuntimeDefault"),
        ],
    };
    settings
        .iter()
        .map(|(field, value)| DebugSecuritySetting {
            field: (*field).into(),
            value: (*value).into(),
        })
        .collect()
}

fn warnings(request: &DebugContainerRequest, host_namespaces: bool) -> Vec<String> {
    let image = &request.image;
    let name = image.rsplit('/').next().unwrap_or_default();
    let floating = !image.contains('@') && (!name.contains(':') || name.ends_with(":latest"));
    let mut warnings = Vec::new();
    if host_namespaces {
        warnings.push("This Pod sets hostPID, so the shell sees every process on the Node, also when a target container is chosen. With enough rights it can reach the Node's files and the Secrets of other Pods.".into());
        warnings.push("This Pod sets hostNetwork, so the shell uses the Node's network. It can reach services that listen only on the Node itself.".into());
    } else if let Some(target) = &request.target_container {
        warnings.push(format!(
            "The shell may read the environment and files of {target} through its processes, including mounted Secrets."
        ));
    }
    if !images().iter().any(|vetted| vetted.reference == *image) {
        warnings.push("This image is not on KubeCove's list. Use one that you trust.".into());
    }
    if floating {
        warnings
            .push("This image has no fixed version, so a later pull can run other content.".into());
    }
    let pod = &request.target.pod_name;
    let owner = pod.rsplit_once('-').map_or("", |(owner, _)| owner);
    warnings.push(format!(
        "ReplicaSet {owner} controls this Pod. Its template does not change, and a replacement Pod has no debug container."
    ));
    warnings
}

impl Script {
    /// The mock's `reset`: a Pod that allows a debug container, which then stays pending.
    fn ready() -> Self {
        Self {
            kubelet: Kubelet::Pending,
            ..Self::default()
        }
    }

    fn permissions(&self) -> Vec<DebugPermission> {
        PERMISSIONS
            .iter()
            .map(|permission| {
                let allowed = !self.denied || *permission != PERMISSIONS[0];
                DebugPermission {
                    allowed,
                    reason: if allowed {
                        "Allowed".into()
                    } else {
                        format!("Kubernetes denied {permission}.")
                    },
                    required_permission: (*permission).into(),
                }
            })
            .collect()
    }

    fn blocked(&self, target: &DebugPodTarget) -> Option<String> {
        self.mirror.then(|| {
            format!(
                "{} is a mirror Pod. The kubelet runs it from a file on its Node, so Kubernetes cannot add a container to it.",
                title(target)
            )
        })
    }

    /// The container as the kubelet reports it now.
    fn observed(&self, status: &DebugContainerStatus) -> DebugContainerStatus {
        let mut status = status.clone();
        match self.kubelet {
            Kubelet::Pending => {}
            Kubelet::Failing => {
                status.phase = DebugContainerPhase::Waiting;
                status.failing = true;
                status.reason = Some("ImagePullBackOff".into());
                status.message = Some(format!("Back-off pulling image \"{}\"", status.image));
            }
            Kubelet::Running => {
                status.phase = DebugContainerPhase::Running;
                status.started_at = Some(NOW.into());
                status.attachable = true;
            }
            Kubelet::Exited => {
                status.phase = DebugContainerPhase::Terminated;
                status.reason = Some("Completed".into());
                status.started_at = Some(NOW.into());
                status.finished_at = Some("2026-06-29T10:04:00Z".into());
                status.exit_code = Some(0);
            }
        }
        status
    }

    fn containers(&self, target: &DebugPodTarget) -> Vec<DebugContainerStatus> {
        self.added
            .iter()
            .filter(|(pod, _)| pod == target)
            .map(|(_, status)| self.observed(status))
            .collect()
    }

    fn state(&self, target: DebugPodTarget) -> Result<DebugContainerState, AppError> {
        if self.replaced {
            return Err(validation(REPLACED));
        }
        let blocked_reason = self.blocked(&target);
        let container = |name: &str| DebugTargetContainer {
            name: name.into(),
            running: true,
        };
        Ok(DebugContainerState {
            available: blocked_reason.is_none() && !self.denied,
            blocked_reason,
            permissions: self.permissions(),
            images: images(),
            target_containers: vec![container("app"), container("sidecar")],
            default_target_container: Some("app".into()),
            shares_process_namespace: false,
            host_processes: self.host_namespaces,
            debug_containers: self.containers(&target),
            target,
        })
    }

    fn preview(
        &mut self,
        request: DebugContainerRequest,
    ) -> Result<DebugContainerPreview, AppError> {
        self.pending = None;
        if self.replaced {
            return Err(validation(REPLACED));
        }
        if let Some(reason) = self.blocked(&request.target) {
            return Err(validation(reason));
        }
        if let Some(denied) = self.permissions().into_iter().find(|item| !item.allowed) {
            return Err(AppError::new(denied.reason, AppErrorKind::Forbidden));
        }
        if self.admission_refuses {
            return Err(AppError::new(
                format!(
                    "Admission refused the debug container: pods \"{}\" is forbidden: violates PodSecurity \"restricted:latest\": unrestricted capabilities (container \"{}\" must set securityContext.capabilities.drop=[\"ALL\"])",
                    request.target.pod_name, NAMES[0]
                ),
                AppErrorKind::AdmissionDenied,
            ));
        }
        let container = NAMES[self.reviews % NAMES.len()];
        self.reviews += 1;
        let command = match request.shell {
            DebugShell::Sh => "/bin/sh",
            DebugShell::Bash => "/bin/bash",
        };
        let (network, processes, process_namespace) = match &request.target_container {
            _ if self.host_namespaces => (
                "uses the network of the Node",
                "every process on the Node".to_owned(),
                "Node",
            ),
            Some(target) => (
                "shares the Pod's network",
                format!("the processes of {target}"),
                target.as_str(),
            ),
            None => (
                "shares the Pod's network",
                "only its own processes".to_owned(),
                "Not shared",
            ),
        };
        let preview = DebugContainerPreview {
            review_id: format!("mock-debug-review-{}", self.reviews),
            resource_version: "41".into(),
            container: container.into(),
            command: vec![command.into()],
            profile: request.profile,
            process_namespace: process_namespace.into(),
            effect: format!(
                "Add the ephemeral container {container} to {}. It runs {command}, {network} and sees {processes}.",
                title(&request.target)
            ),
            persistence: "This container stays in the Pod until the Pod is deleted. Kubernetes cannot remove or change it. Ending its shell stops it, and it never restarts.".into(),
            security: security(request.profile),
            admission_changes: Vec::new(),
            warnings: warnings(&request, self.host_namespaces),
            permissions: self.permissions(),
            image: request.image,
            target_container: request.target_container,
            target: request.target,
        };
        self.pending = Some(preview.clone());
        Ok(preview)
    }

    fn execute(&mut self, review_id: String) -> Result<DebugContainerResult, AppError> {
        let confirmation =
            |message: &str| AppError::new(message, AppErrorKind::ConfirmationRequired);
        if self.used.as_ref() == Some(&review_id) {
            return Err(confirmation(
                "This review was already submitted, so its result is not known here. Check the Pod before you start a new review.",
            ));
        }
        let review = self
            .pending
            .take_if(|review| review.review_id == review_id)
            .ok_or_else(|| {
                confirmation(
                    "Nothing was written. Debug container review is missing, superseded, or already used",
                )
            })?;
        self.used = Some(review_id);
        match self.refusal.take() {
            Some(Refusal::Changed) => {
                return Err(validation(format!(
                    "Nothing was written. {} changed since the review. Review the debug container again.",
                    title(&review.target)
                )));
            }
            Some(Refusal::Replaced) => {
                return Err(validation(format!("Nothing was written. {REPLACED}")));
            }
            Some(Refusal::Denied) => {
                return Err(AppError::new(
                    format!("Nothing was written. Kubernetes denied {}.", PERMISSIONS[0]),
                    AppErrorKind::Forbidden,
                ));
            }
            None => {}
        }
        self.submissions += 1;
        let lost = self.lost.take();
        if lost != Some(LostAnswer::Missing) {
            let status = DebugContainerStatus {
                name: review.container.clone(),
                image: review.image,
                target_container: review.target_container,
                phase: DebugContainerPhase::Pending,
                reason: None,
                message: None,
                failing: false,
                started_at: None,
                finished_at: None,
                exit_code: None,
                attachable: false,
            };
            self.added.push((review.target.clone(), status));
        }
        let (submission, message) = if lost.is_some() {
            (
                DebugSubmission::Unconfirmed,
                "The answer from Kubernetes was lost, so the container may or may not be in the Pod. KubeCove does not send it again. Check the Pod before you start a new review.",
            )
        } else {
            (
                DebugSubmission::Accepted,
                "Kubernetes added the container to the Pod. This does not show that it started.",
            )
        };
        Ok(DebugContainerResult {
            target: review.target,
            container: review.container,
            submission,
            message: message.into(),
            submitted_at: "2026-06-29T10:00:04.512Z".into(),
        })
    }
}

impl DebugContainersFixture {
    /// `configureDebugContainers` of the browser mock.
    // Only the parity driver scripts the Pod.
    #[allow(dead_code)]
    pub fn configure(&self, state: &str) {
        let mut script = self.script.lock().unwrap();
        match state {
            "base" => *script = Script::default(),
            "ready" => *script = Script::ready(),
            "denied" => {
                *script = Script::ready();
                script.denied = true;
            }
            "mirror" => {
                *script = Script::ready();
                script.mirror = true;
            }
            "host-namespaces" => {
                *script = Script::ready();
                script.host_namespaces = true;
            }
            "replaced" => {
                *script = Script::ready();
                script.replaced = true;
            }
            "admission-refused" => {
                *script = Script::ready();
                script.admission_refuses = true;
            }
            "changed-after-review" => script.refusal = Some(Refusal::Changed),
            "replaced-after-review" => script.refusal = Some(Refusal::Replaced),
            "denied-after-review" => script.refusal = Some(Refusal::Denied),
            "lost-answer-stored" => script.lost = Some(LostAnswer::Stored),
            "lost-answer-missing" => script.lost = Some(LostAnswer::Missing),
            "image-pull-failing" => script.kubelet = Kubelet::Failing,
            "running" => script.kubelet = Kubelet::Running,
            "exited" => script.kubelet = Kubelet::Exited,
            state => panic!("unknown debug container state {state}"),
        }
    }

    /// Writes that reached Kubernetes since the last setup.
    #[allow(dead_code)]
    pub fn submissions(&self) -> u64 {
        self.script.lock().unwrap().submissions
    }

    /// Reads of what the Pod allows since the last setup.
    #[allow(dead_code)]
    pub fn reads(&self) -> u64 {
        self.script.lock().unwrap().reads
    }

    pub(in super::super) fn state(&self, target: DebugPodTarget) -> Read<DebugContainerState> {
        let mut script = self.script.lock().unwrap();
        script.reads += 1;
        answer(script.state(target))
    }

    pub(in super::super) fn preview(
        &self,
        request: DebugContainerRequest,
    ) -> Read<DebugContainerPreview> {
        answer(self.script.lock().unwrap().preview(request))
    }

    pub(in super::super) fn execute(
        &self,
        confirmation: DebugContainerConfirmation,
    ) -> Read<DebugContainerResult> {
        answer(self.script.lock().unwrap().execute(confirmation.review_id))
    }

    pub(in super::super) fn status(
        &self,
        request: &DebugContainerStatusRequest,
    ) -> Read<DebugContainerObservation> {
        let script = self.script.lock().unwrap();
        let container = script
            .containers(&request.target)
            .into_iter()
            .find(|status| status.name == request.container);
        answer(Ok(DebugContainerObservation {
            pod: if script.replaced {
                DebugPodPresence::Replaced
            } else {
                DebugPodPresence::Current
            },
            container: container.filter(|_| !script.replaced),
            observed_at: NOW.into(),
        }))
    }

    pub(in super::super) fn attachable(&self, target: &DebugPodTarget, container: &str) -> bool {
        let script = self.script.lock().unwrap();
        let containers = script.containers(target);
        containers
            .iter()
            .any(|status| status.attachable && status.name == container)
    }
}

/// The `Backend` methods of `Fixture` that these containers answer.
macro_rules! fixture {
    () => {
        fn debug_container_state(
            &self,
            request: kubecove_lib::models::DebugContainerStateRequest,
        ) -> Read<kubecove_lib::models::DebugContainerState> {
            self.areas.debug_containers.state(request.target)
        }
        fn preview_debug_container(
            &self,
            request: kubecove_lib::models::DebugContainerRequest,
        ) -> Read<kubecove_lib::models::DebugContainerPreview> {
            self.areas.debug_containers.preview(request)
        }
        fn execute_debug_container(
            &self,
            confirmation: kubecove_lib::models::DebugContainerConfirmation,
        ) -> Read<kubecove_lib::models::DebugContainerResult> {
            self.areas.debug_containers.execute(confirmation)
        }
        fn debug_container_status(
            &self,
            request: kubecove_lib::models::DebugContainerStatusRequest,
        ) -> Read<kubecove_lib::models::DebugContainerObservation> {
            self.areas.debug_containers.status(&request)
        }
        fn attach_debug_container(
            &self,
            request: kubecove_lib::models::DebugAttachRequest,
        ) -> Read<kubecove_gpui::backend::ExecStream> {
            if !self
                .areas
                .debug_containers
                .attachable(&request.target, &request.container)
            {
                let message = format!("Debug container {} is not running", request.container);
                return Box::pin(
                    async move { Err(AppError::new(message, AppErrorKind::Validation)) },
                );
            }
            self.session_controls
                .attach(request, self.live_sessions.source_key.clone())
        }
    };
}
pub(crate) use fixture;
