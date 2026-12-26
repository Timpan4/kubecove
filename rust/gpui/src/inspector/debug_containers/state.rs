//! The state machine of one debug container: setup, review, submit once, then follow it until it
//! runs or ends. The open detail owns the reads and the review, so closing it drops them. A
//! submission is a write that may have reached the cluster, so the inspector owns it until it ends.

use super::super::Inspector;
use super::super::delivery_trace::opened_uid;
use super::super::detail::{Detail, DetailTab, ResourceDetail};
use super::super::recovery::RecoveryKey;
use super::super::request::{InFlight, Query};
use super::form::Form;
use super::model;
use gpui_kit::{Context, ScrollAnchor, Window};
use kubecove_lib::models::{
    AppError, DebugContainerConfirmation, DebugContainerObservation, DebugContainerPreview,
    DebugContainerRequest, DebugContainerResult, DebugContainerState, DebugContainerStateRequest,
    DebugContainerStatus, DebugContainerStatusRequest, DebugPodPresence, DebugPodTarget,
    DebugSubmission,
};
use std::{collections::HashMap, rc::Rc, time::Duration};

/// How often a container that has not started is read again.
const POLL: Duration = Duration::from_secs(2);
/// The same after a failed read.
const RETRY: Duration = Duration::from_secs(10);

/// The debug containers of one open Pod.
pub(in crate::inspector) struct DebugContainers {
    /// Its UID is empty when neither the list nor the details reported one.
    pub(super) target: DebugPodTarget,
    pub(super) state: Query<DebugContainerState>,
    /// Every ephemeral container in the Pod, from the newest read.
    pub(super) containers: Vec<DebugContainerStatus>,
    pub(super) presence: DebugPodPresence,
    /// A read of the Pod settled since the last submission.
    pub(super) checked: bool,
    pub(super) check_error: Option<String>,
    pub(super) form: Option<Form>,
    pub(super) step: Step,
    pub(super) anchor: ScrollAnchor,
    /// The details already show an ephemeral container.
    listed: bool,
    /// The next or running read of the submitted container.
    check: Option<InFlight>,
}

/// One review's lifecycle. A step that waits for a read owns it, so leaving the step cancels it.
#[derive(Default)]
pub(super) enum Step {
    #[default]
    Idle,
    /// Rust checks the Pod, the permissions and a server dry run.
    Checking {
        _read: InFlight,
    },
    Review(Box<DebugContainerPreview>),
    /// Nothing was written. The user can review again.
    Refused(String),
}

/// A confirmed review whose only attempt runs. Dropping it could abort the write.
struct Submission {
    id: Rc<()>,
    key: RecoveryKey,
    _call: InFlight,
}

/// What Kubernetes answered to the last submission. It never says that the container runs.
pub(super) struct Answer {
    /// Chosen before the write, so it finds the container also after a lost answer.
    pub(super) container: String,
    pub(super) unconfirmed: bool,
    pub(super) message: String,
}

/// Submissions, their answers, and refusals whose detail closed before they arrived. Each one
/// belongs to the visit with its epoch.
#[derive(Default)]
pub(in crate::inspector) struct DebugSubmissions {
    running: Vec<Submission>,
    answered: HashMap<RecoveryKey, (u64, Answer)>,
    refused: HashMap<RecoveryKey, (u64, String)>,
}

impl DebugContainers {
    /// `None` for anything but a Pod.
    pub(in crate::inspector) fn new(
        detail: &ResourceDetail,
        _window: &mut Window,
        _cx: &mut Context<Inspector>,
    ) -> Option<Self> {
        let summary = &detail.data.summary;
        let pod = summary.kind == "Pod"
            && summary.dynamic != Some(true)
            && summary
                .api_version
                .as_deref()
                .is_none_or(|version| version == "v1");
        if !pod {
            return None;
        }
        let listed = detail.data.status.as_ref().is_some_and(|status| {
            status["ephemeralContainerStatuses"]
                .as_array()
                .is_some_and(|statuses| !statuses.is_empty())
        });
        Some(Self {
            target: DebugPodTarget {
                cluster_context: summary.cluster.clone(),
                namespace: summary.namespace.clone()?,
                pod_name: summary.name.clone(),
                pod_uid: opened_uid(detail).unwrap_or_default(),
            },
            state: Query::default(),
            containers: Vec::new(),
            presence: DebugPodPresence::Current,
            checked: false,
            check_error: None,
            form: None,
            step: Step::Idle,
            anchor: ScrollAnchor::for_handle(detail.scroll.clone()),
            listed,
            check: None,
        })
    }

    pub(super) fn key(&self) -> RecoveryKey {
        RecoveryKey::new(&self.target.cluster_context, &self.target.pod_uid)
    }

    pub(super) fn identified(&self) -> bool {
        !self.target.pod_uid.is_empty()
    }

    pub(super) fn checking(&self) -> bool {
        matches!(self.step, Step::Checking { .. })
    }

    pub(super) fn container(&self, name: &str) -> Option<&DebugContainerStatus> {
        self.containers.iter().find(|status| status.name == name)
    }
}

pub(super) fn open(detail: &mut Detail) -> Option<&mut DebugContainers> {
    match detail {
        Detail::Ready(detail) => detail.debug_containers.as_mut(),
        _ => None,
    }
}

impl Inspector {
    /// Runs when a tab with the section opens. A Pod without debug containers costs no read until
    /// the user opens the form.
    pub(in crate::inspector) fn load_debug_containers(&mut self, cx: &mut Context<Self>) {
        let epoch = self.recovery_epoch();
        let Some(debug) = open(&mut self.detail).filter(|debug| debug.identified()) else {
            return;
        };
        let key = debug.key();
        if let Some((reviewed_in, message)) = self.debug.refused.remove(&key)
            && reviewed_in == epoch
        {
            debug.step = Step::Refused(message);
        }
        let wanted = debug.listed || debug.form.is_some() || !debug.state.pending();
        if wanted || self.debug_answer(&key).is_some() {
            self.read_debug_containers(cx);
        }
    }

    /// Reads the Pod again after a terminal in one of its debug containers ended.
    pub(in crate::inspector) fn debug_attach_ended(&mut self, uid: &str, cx: &mut Context<Self>) {
        if self.shows_debug_containers()
            && open(&mut self.detail).is_some_and(|debug| debug.target.pod_uid == uid)
        {
            self.read_debug_containers(cx);
        }
    }

    fn shows_debug_containers(&self) -> bool {
        matches!(&self.detail, Detail::Ready(detail)
            if matches!(detail.tab, DetailTab::Details | DetailTab::Exec))
    }

    /// Reads the choices, the permissions and every debug container. It replaces an older read.
    pub(super) fn read_debug_containers(&mut self, cx: &mut Context<Self>) {
        let kubeconfig_env_var = self.session_env_var();
        let Some(debug) = open(&mut self.detail) else {
            return;
        };
        let read = self.timings.measure(
            "get_debug_container_state",
            self.backend
                .debug_container_state(DebugContainerStateRequest {
                    target: debug.target.clone(),
                    kubeconfig_env_var,
                }),
        );
        debug.state.clear_failure();
        // The detail owns this read, so it only settles the detail that started it.
        debug.state.start(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| this.show_debug_state(result, cx));
        }));
        cx.notify();
    }

    fn show_debug_state(
        &mut self,
        result: Result<DebugContainerState, AppError>,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let Some(debug) = open(&mut self.detail) else {
            return;
        };
        if let Ok(state) = &result {
            debug.containers.clone_from(&state.debug_containers);
            debug.presence = DebugPodPresence::Current;
            debug.checked = true;
            debug.check_error = None;
            if let Some(form) = &mut debug.form {
                form.fill(state);
            }
        }
        debug.state.settle(result);
        self.follow_debug_container(POLL, cx);
    }

    /// The answer to the last submission in this visit, also after its detail was reopened.
    pub(super) fn debug_answer(&self, key: &RecoveryKey) -> Option<&Answer> {
        let (epoch, answer) = self.debug.answered.get(key)?;
        (*epoch == self.recovery_epoch()).then_some(answer)
    }

    pub(super) fn debug_submitting(&self, key: &RecoveryKey) -> bool {
        self.debug
            .running
            .iter()
            .any(|submission| submission.key == *key)
    }

    /// Whether a new review has to wait: a write runs, or the last one is unconfirmed and nothing
    /// has read the Pod since.
    pub(super) fn debug_locked(&self, debug: &DebugContainers) -> bool {
        let key = debug.key();
        self.debug_submitting(&key)
            || self
                .debug_answer(&key)
                .is_some_and(|answer| answer.unconfirmed && !debug.checked)
    }

    pub(in crate::inspector) fn open_debug_form(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(debug) = open(&mut self.detail).filter(|debug| debug.identified()) else {
            return;
        };
        if debug.form.is_none() {
            debug.form = Some(Form::new(window, cx));
        }
        debug.step = Step::Idle;
        debug.anchor.scroll_to(window, cx);
        self.read_debug_containers(cx);
    }

    pub(super) fn close_debug_form(&mut self, cx: &mut Context<Self>) {
        if let Some(debug) = open(&mut self.detail) {
            debug.form = None;
            debug.step = Step::Idle;
            cx.notify();
        }
    }

    pub(super) fn change_debug_form(
        &mut self,
        change: impl FnOnce(&mut Form, &DebugContainerState),
        cx: &mut Context<Self>,
    ) {
        if let Some(debug) = open(&mut self.detail)
            && let (Some(form), Some(state)) = (&mut debug.form, debug.state.data())
        {
            change(form, state);
            // A check that still runs is for the earlier choices.
            debug.step = Step::Idle;
            cx.notify();
        }
    }

    /// Starts a review of the chosen options, which replaces the open one here and in Rust.
    pub(super) fn review_debug_container(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kubeconfig_env_var = self.session_env_var();
        if let Detail::Ready(detail) = &self.detail
            && let Some(debug) = &detail.debug_containers
            && self.debug_locked(debug)
        {
            return;
        }
        let Some(debug) = open(&mut self.detail) else {
            return;
        };
        let (Some(form), Some(state)) = (&debug.form, debug.state.data()) else {
            return;
        };
        let Some(image) = form.image(state, cx).filter(|_| state.available) else {
            return;
        };
        let request = DebugContainerRequest {
            target: debug.target.clone(),
            image,
            target_container: form.target.clone(),
            shell: form.shell,
            profile: form.profile,
            kubeconfig_env_var,
        };
        let read = self.timings.measure(
            "preview_debug_container",
            self.backend.preview_debug_container(request),
        );
        let check = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                cx.notify();
                let Some(debug) = open(&mut this.detail) else {
                    return;
                };
                let refused = result.is_err();
                debug.step = match result {
                    Ok(preview) => Step::Review(Box::new(preview)),
                    Err(error) => Step::Refused(error.message),
                };
                debug.anchor.scroll_to(window, cx);
                if refused {
                    // The listed permissions can be older than the reason of this refusal.
                    this.read_debug_containers(cx);
                }
            });
        });
        debug.step = Step::Checking {
            _read: check.into(),
        };
        cx.notify();
    }

    /// Drops the review or the refusal and shows the form again. Nothing was written.
    pub(super) fn leave_debug_review(&mut self, cx: &mut Context<Self>) {
        if let Some(debug) = open(&mut self.detail) {
            debug.step = Step::Idle;
            cx.notify();
        }
    }

    /// Submits the review once. It is taken first, so a second click finds none.
    pub(super) fn submit_debug_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let epoch = self.recovery_epoch();
        let Some(debug) =
            open(&mut self.detail).filter(|debug| matches!(debug.step, Step::Review(_)))
        else {
            return;
        };
        let Step::Review(preview) = std::mem::take(&mut debug.step) else {
            return;
        };
        let key = debug.key();
        debug.anchor.scroll_to(window, cx);
        let DebugContainerPreview {
            review_id,
            container,
            ..
        } = *preview;
        let write = self.timings.measure(
            "execute_debug_container",
            self.backend
                .execute_debug_container(DebugContainerConfirmation { review_id }),
        );
        let id = Rc::new(());
        let current = id.clone();
        let reviewed = key.clone();
        let call = cx.spawn(async move |this, cx| {
            let result = write.await;
            let _ = this.update(cx, |this, cx| {
                this.debug
                    .running
                    .retain(|submission| !Rc::ptr_eq(&submission.id, &current));
                this.finish_debug_submission(reviewed, epoch, container, result, cx);
                cx.notify();
            });
        });
        // An earlier answer would read as the answer to this submission.
        self.debug.answered.remove(&key);
        self.debug.running.push(Submission {
            id,
            key,
            _call: call.into(),
        });
        cx.notify();
    }

    fn finish_debug_submission(
        &mut self,
        key: RecoveryKey,
        epoch: u64,
        container: String,
        result: Result<DebugContainerResult, AppError>,
        cx: &mut Context<Self>,
    ) {
        if epoch != self.recovery_epoch() {
            return;
        }
        let (unconfirmed, message) = match result {
            Ok(result) => (
                result.submission == DebugSubmission::Unconfirmed,
                result.message,
            ),
            Err(error) if model::nothing_written(&error) => {
                match open(&mut self.detail).filter(|debug| debug.key() == key) {
                    Some(debug) => {
                        debug.step = Step::Refused(error.message);
                        self.read_debug_containers(cx);
                    }
                    None => {
                        self.debug.refused.insert(key, (epoch, error.message));
                    }
                }
                return;
            }
            // The write may have happened, so nothing sends it again.
            Err(error) => (true, model::lost_answer(error)),
        };
        let answer = Answer {
            container: container.clone(),
            unconfirmed,
            message,
        };
        self.debug.answered.insert(key.clone(), (epoch, answer));
        if let Some(debug) = open(&mut self.detail).filter(|debug| debug.key() == key) {
            debug.form = None;
            // It may have started before the write.
            debug.state.cancel();
            debug.checked = false;
            self.check_debug_container(container, Duration::ZERO, cx);
        }
    }

    /// "Check again": the submitted container, and the others when there are any.
    pub(super) fn check_debug_containers(&mut self, cx: &mut Context<Self>) {
        let Some(key) = open(&mut self.detail).map(|debug| debug.key()) else {
            return;
        };
        let submitted = self
            .debug_answer(&key)
            .map(|answer| answer.container.clone());
        let others = open(&mut self.detail).is_some_and(|debug| {
            debug
                .containers
                .iter()
                .any(|status| Some(&status.name) != submitted.as_ref())
        });
        if others || submitted.is_none() {
            self.read_debug_containers(cx);
        }
        if let Some(container) = submitted {
            self.check_debug_container(container, Duration::ZERO, cx);
        }
    }

    /// Reads one container after `delay`, unless the section no longer shows by then.
    fn check_debug_container(
        &mut self,
        container: String,
        delay: Duration,
        cx: &mut Context<Self>,
    ) {
        let Some(debug) = open(&mut self.detail) else {
            return;
        };
        let check = cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let read = this.update(cx, |this, _| {
                let shown = this.shows_debug_containers();
                let kubeconfig_env_var = this.session_env_var();
                let debug = open(&mut this.detail)?;
                if !shown {
                    // Returning to the section reads the Pod again.
                    debug.check = None;
                    return None;
                }
                let request = DebugContainerStatusRequest {
                    target: debug.target.clone(),
                    container: container.clone(),
                    kubeconfig_env_var,
                };
                let read = this.backend.debug_container_status(request);
                Some(this.timings.measure("get_debug_container_status", read))
            });
            let Ok(Some(read)) = read else {
                return;
            };
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.show_debug_status(&container, result, cx);
            });
        });
        debug.check = Some(check.into());
        cx.notify();
    }

    fn show_debug_status(
        &mut self,
        container: &str,
        result: Result<DebugContainerObservation, AppError>,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let Some(debug) = open(&mut self.detail) else {
            return;
        };
        debug.check = None;
        let delay = match result {
            Ok(observation) => {
                debug.check_error = None;
                debug.checked = true;
                debug.presence = observation.pod;
                let known = debug
                    .containers
                    .iter()
                    .position(|status| status.name == container);
                match (known, observation.container) {
                    (Some(index), Some(status)) => debug.containers[index] = status,
                    (None, Some(status)) => debug.containers.push(status),
                    (Some(index), None) => {
                        debug.containers.remove(index);
                    }
                    (None, None) => {}
                }
                POLL
            }
            Err(error) => {
                debug.check_error = Some(error.message);
                RETRY
            }
        };
        self.follow_debug_container(delay, cx);
    }

    /// Reads the submitted container again while it can still start. An unconfirmed one that the
    /// Pod does not have waits for the user.
    fn follow_debug_container(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let Some(key) = open(&mut self.detail).map(|debug| debug.key()) else {
            return;
        };
        let Some((container, unconfirmed)) = self
            .debug_answer(&key)
            .map(|answer| (answer.container.clone(), answer.unconfirmed))
        else {
            return;
        };
        let waits = open(&mut self.detail).is_some_and(|debug| {
            debug.check.is_none()
                && debug.presence == DebugPodPresence::Current
                && debug
                    .container(&container)
                    .map_or(!unconfirmed, model::starting)
        });
        if waits {
            self.check_debug_container(container, delay, cx);
        }
    }
}
