//! Why a Deployment rollout is stuck, mirroring `RolloutDiagnosis.svelte`. The
//! Details tab and the incident guide each hold one [`Rollout`] for the exact
//! object they show. The slot owns its read, so replacing it cancels the read
//! and a late reply can never reach another object.

mod changes;
mod history;
mod live;
mod text;
mod view;

pub(super) use history::ObservedHistory;

use super::Inspector;
use super::detail::{Detail, DetailTab};
use super::live_data::RECOVERY;
use chrono::Utc;
use gpui_kit::{Context, FocusHandle, Task};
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
    /// What changed around the open object. Only the detail's rollout has it.
    changes: Option<history::HistoryView>,
    changes_open: bool,
    changes_focus: FocusHandle,
    refresh: mpsc::Sender<()>,
    /// `None` while the view that shows the card is closed.
    task: Option<Task<()>>,
}

impl Rollout {
    fn shows(&self, resource: &ResourceSummary) -> bool {
        history::same_resource(&self.resource, resource)
    }

    pub(super) fn data(&self) -> Option<&RolloutDiagnosis> {
        self.data.as_ref()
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
        let resource = resource.filter(has_rollout);
        if slot == RolloutSlot::Detail
            && let Some(resource) = &resource
        {
            let link = self.rollout_link(resource);
            self.observed.watch(resource, link, Utc::now());
            self.observed.open();
        }
        let Some(held) = self.rollout_slot(slot) else {
            return;
        };
        let Some(resource) = resource else {
            *held = None;
            return;
        };
        let previous = held.take().filter(|rollout| rollout.shows(&resource));
        let (refresh, mut requested) = mpsc::channel(1);
        let read_resource = resource.clone();
        let task = cx.spawn(async move |this, cx| {
            loop {
                let Ok(ticket) = this.update(cx, |this, _| this.observed.begin()) else {
                    return;
                };
                let result = backend.rollout_diagnosis(read_resource.clone()).await;
                let Ok(timed) =
                    this.update(cx, |this, cx| this.apply_rollout(slot, ticket, result, cx))
                else {
                    return;
                };
                let mut timer = timed.then(|| Box::pin(cx.background_executor().timer(RECOVERY)));
                poll_fn(|cx| {
                    let elapsed = timer
                        .as_mut()
                        .is_some_and(|timer| timer.as_mut().poll(cx).is_ready());
                    if requested.poll_recv(cx).is_ready() || elapsed {
                        Poll::Ready(())
                    } else {
                        Poll::Pending
                    }
                })
                .await;
            }
        });
        let changes_focus = cx.focus_handle().tab_stop(true);
        let (data, error) = previous.map_or((None, None), |rollout| (rollout.data, rollout.error));
        *held = Some(Rollout {
            resource,
            data,
            error,
            changes: None,
            changes_open: false,
            changes_focus,
            refresh,
            task: Some(task),
        });
        if slot == RolloutSlot::Detail {
            self.update_observed_changes();
        }
    }

    /// Whether to read again on a timer. A Pod without a Deployment never gains
    /// one, so only a change its watch reports reads it again.
    fn apply_rollout(
        &mut self,
        slot: RolloutSlot,
        ticket: u64,
        result: Result<RolloutDiagnosis, AppError>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(Some(rollout)) = self.rollout_slot(slot) else {
            return false;
        };
        let mut timed = true;
        let result = result.map_err(|error| redact_sensitive_detail(&error.message));
        let resource = rollout.resource.clone();
        if slot == RolloutSlot::Detail {
            // The page can have changed its watches since the last read.
            let link = self.rollout_link(&resource);
            self.observed.watch(&resource, link, Utc::now());
            match &result {
                Ok(diagnosis) => {
                    if self.observed.observe(ticket, diagnosis, Utc::now()) {
                        self.mark_summary_stale();
                        self.refresh_delivery(cx);
                    }
                    self.refresh_stale_summary(cx);
                }
                Err(message) => self.observed.failed(&resource, message, Utc::now()),
            }
        }
        let Some(Some(rollout)) = self.rollout_slot(slot) else {
            return false;
        };
        match result {
            Ok(diagnosis) => {
                timed = diagnosis.state != RolloutState::NotApplicable;
                rollout.data = Some(diagnosis);
                rollout.error = None;
            }
            Err(message) => rollout.error = Some(message),
        }
        if slot == RolloutSlot::Detail {
            self.update_observed_changes();
        }
        cx.notify();
        timed
    }

    fn refresh_rollout(&mut self, slot: RolloutSlot) {
        if let Some(Some(rollout)) = self.rollout_slot(slot) {
            // A full channel already holds the next refresh.
            let _ = rollout.refresh.try_send(());
        }
    }
}
