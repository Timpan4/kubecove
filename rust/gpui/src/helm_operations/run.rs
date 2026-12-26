//! The start of a reviewed operation and the run it becomes. This side only reads the run. A lost
//! answer to the start is looked up in the session's runs and never sent again.

use super::model;
use super::task::{HelmTask, Phase, TaskEvent};
use crate::backend::Read;
use gpui_kit::{AsyncApp, Context, Task, WeakEntity, Window};
use kubecove_lib::models::{
    AppError, HelmOperationConfirmation, HelmOperationPreview, HelmOperationRun,
    HelmOperationRunRequest, PlanRunState,
};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

pub(super) const POLL: Duration = Duration::from_secs(1);
/// The wait doubles after each failed read, up to 16 seconds.
const MAX_BACKOFF: u32 = 4;

pub(super) struct Lost {
    pub(super) preview: Rc<HelmOperationPreview>,
    /// Runs from before the start, so an earlier run of the release is not taken for this one.
    known: HashSet<String>,
    /// What the backend answered when it refused the start.
    refusal: Option<String>,
    /// The runs were read once, or that read failed. Until then the start waits for an answer.
    pub(super) looked: bool,
    /// Why the runs could not be read.
    pub(super) error: Option<String>,
    pub(super) look: Option<Task<()>>,
}

pub(super) struct Following {
    pub(super) run: HelmOperationRun,
    /// The backend no longer has the run.
    pub(super) lost: bool,
    /// Why the last read failed. The run goes on without this view.
    pub(super) contact: Option<String>,
    pub(super) stop_error: Option<String>,
    pub(super) stop: Option<Task<()>>,
    poll: Option<Task<()>>,
}

enum Contact {
    Found(Box<HelmOperationRun>),
    Gone,
    Failed(AppError),
}

impl HelmTask {
    /// Sends the review ID. Leaving the review first is what makes a second click find none.
    pub(super) fn start(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Phase::Review { preview, .. } = &self.phase else {
            return;
        };
        let Some(review_id) = preview.review_id.clone() else {
            return;
        };
        let preview = preview.clone();
        let reviewed = preview.clone();
        let runs = self.runs();
        let call = cx.spawn(async move |this, cx| {
            let known: HashSet<String> = match runs.await {
                Ok(runs) => runs.into_iter().map(|run| run.run_id).collect(),
                Err(error) => {
                    // The review is still unused, so the user can confirm it again.
                    let _ = this.update(cx, |this, cx| {
                        this.phase = Phase::Review {
                            preview: reviewed,
                            error: Some(format!(
                                "Nothing was started. The runs of this session could not be read. {}",
                                error.message
                            )),
                        };
                        cx.notify();
                    });
                    return;
                }
            };
            let Ok(start) = this.update(cx, |this, _| {
                let confirmation = HelmOperationConfirmation { review_id };
                let start = this.backend.start_helm_operation(confirmation);
                this.timings.measure("start_helm_operation", start)
            }) else {
                return;
            };
            let result = start.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(run) => this.started(run, cx),
                Err(error) => {
                    this.phase = Phase::Lost(Box::new(Lost {
                        preview: reviewed,
                        known,
                        refusal: model::is_refusal(&error).then_some(error.message),
                        looked: false,
                        error: None,
                        look: None,
                    }));
                    this.look_for_run(cx);
                }
            });
        });
        self.phase = Phase::Starting {
            preview,
            _call: call,
        };
        cx.notify();
    }

    fn runs(&self) -> Read<Vec<HelmOperationRun>> {
        self.timings.measure(
            "list_helm_operation_runs",
            self.backend.helm_operation_runs(),
        )
    }

    /// Looks for the run of a start that was not answered with one.
    pub(super) fn look_for_run(&mut self, cx: &mut Context<Self>) {
        if !matches!(&self.phase, Phase::Lost(lost) if lost.look.is_none()) {
            return;
        }
        let runs = self.runs();
        let look = cx.spawn(async move |this, cx| {
            let result = runs.await;
            let _ = this.update(cx, |this, cx| this.looked_for_run(result, cx));
        });
        if let Phase::Lost(lost) = &mut self.phase {
            lost.look = Some(look);
        }
        cx.notify();
    }

    fn looked_for_run(
        &mut self,
        result: Result<Vec<HelmOperationRun>, AppError>,
        cx: &mut Context<Self>,
    ) {
        let Phase::Lost(lost) = &mut self.phase else {
            return;
        };
        lost.look = None;
        lost.looked = true;
        lost.error = None;
        cx.notify();
        let runs = match result {
            Ok(runs) => runs,
            Err(error) => {
                lost.error = Some(match &lost.refusal {
                    Some(refusal) => format!("{refusal} {}", error.message),
                    None => error.message,
                });
                return;
            }
        };
        let preview = lost.preview.clone();
        let run = runs.into_iter().find(|run| {
            !lost.known.contains(&run.run_id)
                && run.target == preview.target
                && run.operation == preview.operation
        });
        if let Some(run) = run {
            self.started(run, cx);
        } else if let Some(message) = lost.refusal.take() {
            self.stale = true;
            self.turn(Phase::Refused { preview, message }, cx);
        }
    }

    fn started(&mut self, run: HelmOperationRun, cx: &mut Context<Self>) {
        self.diffs.clear();
        self.unfolded = false;
        let active = model::is_active(&run);
        self.turn(Phase::Run(Box::new(Following::new(run))), cx);
        if active {
            self.poll(POLL, cx);
        } else {
            cx.emit(TaskEvent::Finished);
        }
    }

    /// Reads the run until it ends. Only one loop runs, because a new one drops the one before it.
    pub(super) fn poll(&mut self, first: Duration, cx: &mut Context<Self>) {
        let Phase::Run(following) = &mut self.phase else {
            return;
        };
        if !following.active() {
            return;
        }
        let run_id = following.run.run_id.clone();
        following.poll = Some(cx.spawn(async move |this, cx| {
            let (mut wait, mut failures) = (first, 0);
            loop {
                if !wait.is_zero() {
                    cx.background_executor().timer(wait).await;
                }
                let Some(contact) = read_run(&this, &run_id, cx).await else {
                    return;
                };
                failures = if matches!(contact, Contact::Failed(_)) {
                    (failures + 1).min(MAX_BACKOFF)
                } else {
                    0
                };
                wait = POLL * 2u32.pow(failures);
                let goes_on = this.update(cx, |this, cx| {
                    this.contacted(contact, cx);
                    this.active()
                });
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
        }));
    }

    fn contacted(&mut self, contact: Contact, cx: &mut Context<Self>) {
        let Phase::Run(following) = &mut self.phase else {
            return;
        };
        if !following.active() {
            return;
        }
        match contact {
            Contact::Found(run) => {
                if following.contact.take().is_some() {
                    cx.notify();
                }
                self.follow(*run, cx);
            }
            Contact::Gone => {
                following.lost = true;
                following.contact = None;
                following.stop = None;
                model::lose(&mut following.run);
                cx.emit(TaskEvent::Finished);
                cx.notify();
            }
            Contact::Failed(error) => {
                following.contact = Some(error.message);
                cx.notify();
            }
        }
    }

    fn follow(&mut self, run: HelmOperationRun, cx: &mut Context<Self>) {
        let Phase::Run(following) = &mut self.phase else {
            return;
        };
        if !following.active() || model::is_older(&run, &following.run) || run == following.run {
            return;
        }
        following.run = run;
        if !following.active() {
            following.stop_error = None;
            cx.emit(TaskEvent::Finished);
        }
        cx.notify();
    }

    /// Asks for a stop. The write in flight still finishes.
    pub(super) fn stop(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Phase::Run(following) = &mut self.phase else {
            return;
        };
        if !following.can_stop() {
            return;
        }
        let request = HelmOperationRunRequest {
            run_id: following.run.run_id.clone(),
        };
        let stop = self.timings.measure(
            "stop_helm_operation_run",
            self.backend.stop_helm_operation_run(request),
        );
        following.stop_error = None;
        following.stop = Some(cx.spawn(async move |this, cx| {
            let result = stop.await;
            let _ = this.update(cx, |this, cx| {
                let Phase::Run(following) = &mut this.phase else {
                    return;
                };
                following.stop = None;
                match result {
                    Ok(run) => this.follow(run, cx),
                    Err(error) if following.active() => {
                        following.stop_error = Some(format!(
                            "The stop could not be confirmed. {}",
                            error.message
                        ));
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Following {
    pub(super) fn new(run: HelmOperationRun) -> Self {
        Self {
            run,
            lost: false,
            contact: None,
            stop_error: None,
            stop: None,
            poll: None,
        }
    }

    pub(super) fn active(&self) -> bool {
        !self.lost && model::is_active(&self.run)
    }

    pub(super) fn can_stop(&self) -> bool {
        !self.lost && self.stop.is_none() && self.run.state == PlanRunState::Running
    }
}

/// Reads one run, and the list of runs when that fails: only a list without the run shows that it
/// is gone. `None` when the view is gone.
async fn read_run(this: &WeakEntity<HelmTask>, run_id: &str, cx: &mut AsyncApp) -> Option<Contact> {
    let request = HelmOperationRunRequest {
        run_id: run_id.to_owned(),
    };
    let read = this
        .update(cx, |this, _| {
            let read = this.backend.helm_operation_run(request);
            this.timings.measure("get_helm_operation_run", read)
        })
        .ok()?;
    let error = match read.await {
        Ok(run) => return Some(Contact::Found(Box::new(run))),
        Err(error) => error,
    };
    let runs = this.update(cx, |this, _| this.runs()).ok()?;
    Some(match runs.await {
        Ok(runs) => runs
            .into_iter()
            .find(|run| run.run_id == run_id)
            .map_or(Contact::Gone, |run| Contact::Found(Box::new(run))),
        Err(_) => Contact::Failed(error),
    })
}
