//! Why a Deployment rollout is stuck, mirroring `RolloutDiagnosis.svelte`. The
//! Details tab and the incident guide each hold one [`Rollout`] for the exact
//! object they show. The slot owns its read, so replacing it cancels the read
//! and a late reply can never reach another object.

mod text;
mod view;

use super::Inspector;
use super::detail::{Detail, DetailTab};
use super::live_data::RECOVERY;
use gpui_kit::{Context, Task};
use kubecove_lib::models::{
    AppError, ResourceSummary, RolloutDiagnosis, RolloutState, redact_sensitive_detail,
};
use std::{future::poll_fn, task::Poll};
use tokio::sync::mpsc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RolloutSlot {
    Detail,
    Incident,
}

pub(super) struct Rollout {
    resource: ResourceSummary,
    data: Option<RolloutDiagnosis>,
    /// The last read's failure. `data` stays from the read before it.
    error: Option<String>,
    refresh: mpsc::Sender<()>,
    /// `None` while the view that shows the card is closed.
    task: Option<Task<()>>,
}

impl Rollout {
    fn shows(&self, resource: &ResourceSummary) -> bool {
        self.resource.cluster == resource.cluster
            && self.resource.kind == resource.kind
            && self.resource.namespace == resource.namespace
            && self.resource.name == resource.name
            && self.resource.uid == resource.uid
    }

    /// `verifiedOwner`: the Deployment that a Pod's read confirmed by owner UID. One that only an
    /// owner reference names was not read, so it has no replica counts.
    pub(super) fn verified_owner(&self) -> Option<ResourceSummary> {
        let data = self.data.as_ref()?;
        data.replicas.as_ref()?;
        data.deployment.as_ref().map(text::resource)
    }

    /// Stops reading and keeps what was read for when the view opens again.
    pub(super) fn pause(&mut self) {
        self.task = None;
    }
}

/// `hasRollout`: a Deployment, or a Pod that a Deployment may own.
fn has_rollout(resource: &ResourceSummary) -> bool {
    let version = resource.api_version.as_deref();
    resource.dynamic != Some(true)
        && resource.namespace.is_some()
        && match resource.kind.as_str() {
            "Deployment" => version.is_none_or(|version| version == "apps/v1"),
            "Pod" => version.is_none_or(|version| version == "v1"),
            _ => false,
        }
}

impl Inspector {
    fn rollout_slot(&mut self, slot: RolloutSlot) -> Option<&mut Option<Rollout>> {
        match slot {
            RolloutSlot::Detail => match &mut self.detail {
                Detail::Ready(detail) => Some(&mut detail.rollout),
                _ => None,
            },
            RolloutSlot::Incident => Some(&mut self.incidents.rollout),
        }
    }

    /// Follows the open resource's rollout while its Details tab shows.
    pub(super) fn sync_detail_rollout(&mut self, cx: &mut Context<Self>) {
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        if detail.tab != DetailTab::Details {
            if let Some(rollout) = &mut detail.rollout {
                rollout.pause();
            }
            return;
        }
        let mut resource = detail.data.summary.clone();
        // The object that was opened. A recreated one is reported as replaced.
        if detail.listed_uid.is_some() {
            resource.uid = detail.listed_uid.clone();
        }
        self.follow_rollout(RolloutSlot::Detail, Some(resource), cx);
    }

    /// Reads the rollout of `resource` now and again every [`RECOVERY`].
    pub(super) fn follow_rollout(
        &mut self,
        slot: RolloutSlot,
        resource: Option<ResourceSummary>,
        cx: &mut Context<Self>,
    ) {
        let backend = self.backend.clone();
        let Some(held) = self.rollout_slot(slot) else {
            return;
        };
        let Some(resource) = resource.filter(has_rollout) else {
            *held = None;
            return;
        };
        let previous = held.take().filter(|rollout| rollout.shows(&resource));
        let (refresh, mut requested) = mpsc::channel(1);
        let read_resource = resource.clone();
        let task = cx.spawn(async move |this, cx| {
            loop {
                let result = backend.rollout_diagnosis(read_resource.clone()).await;
                let follow = this.update(cx, |this, cx| this.apply_rollout(slot, result, cx));
                if !matches!(follow, Ok(true)) {
                    return;
                }
                let mut timer = Box::pin(cx.background_executor().timer(RECOVERY));
                poll_fn(|cx| {
                    if requested.poll_recv(cx).is_ready() || timer.as_mut().poll(cx).is_ready() {
                        Poll::Ready(())
                    } else {
                        Poll::Pending
                    }
                })
                .await;
            }
        });
        let (data, error) = previous.map_or((None, None), |rollout| (rollout.data, rollout.error));
        *held = Some(Rollout {
            resource,
            data,
            error,
            refresh,
            task: Some(task),
        });
    }

    /// Whether to keep reading. A Pod without a Deployment never gains one.
    fn apply_rollout(
        &mut self,
        slot: RolloutSlot,
        result: Result<RolloutDiagnosis, AppError>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(Some(rollout)) = self.rollout_slot(slot) else {
            return false;
        };
        let mut follow = true;
        match result {
            Ok(diagnosis) => {
                follow = diagnosis.state != RolloutState::NotApplicable;
                rollout.data = Some(diagnosis);
                rollout.error = None;
            }
            Err(error) => rollout.error = Some(redact_sensitive_detail(&error.message)),
        }
        cx.notify();
        follow
    }

    fn refresh_rollout(&mut self, slot: RolloutSlot) {
        if let Some(Some(rollout)) = self.rollout_slot(slot) {
            // A full channel already holds the next refresh.
            let _ = rollout.refresh.try_send(());
        }
    }
}
