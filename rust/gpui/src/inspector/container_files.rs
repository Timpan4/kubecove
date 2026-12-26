//! The Container files section of the Details tab (ADR 0049): browse one directory at a time,
//! review one transfer, then follow it.
//!
//! All state belongs to the open detail, the running transfer too. A detail keeps its state while
//! its tabs change, and closing it or opening another object drops the state. That cancels the
//! reads and the transfer.

mod model;
mod review;
mod state;
mod transfer;
mod view;

use super::delivery_trace::live_uid;
use super::detail::{Detail, ResourceDetail};
use super::request::InFlight;
use super::{Choices, Inspector, area};
use gpui_kit::component::{
    IndexPath,
    input::{InputEvent, InputState},
    select::{SearchableVec, SelectEvent, SelectState},
};
use gpui_kit::{
    AnyElement, AppContext, Context, Entity, FocusHandle, SharedString, Subscription, Window,
};
use kubecove_lib::models::{AppError, ContainerFileTarget, ContainerFilesListing, ResourceSummary};
use std::rc::Rc;

pub(super) struct ContainerFiles {
    /// The open Pod, with the UID the user opened.
    pod: ResourceSummary,
    /// The containers of the Pod's status, debug containers included.
    containers: Vec<String>,
    container: String,
    picker: Entity<Choices>,
    path: Entity<InputState>,
    /// The user asked for the files. Until then nothing runs in the container.
    opened: bool,
    /// The path of the last read, as the user typed it.
    requested: String,
    read: Option<InFlight>,
    /// The open directory. It stays while the next one is read, and a failed read drops it.
    listing: Option<Rc<ContainerFilesListing>>,
    failure: Option<AppError>,
    list_focus: FocusHandle,
    step: state::Step,
    /// Why the file dialog did not open.
    problem: Option<String>,
    transfer: Option<transfer::Transfer>,
    /// The watched rows named another Pod while a transfer ran.
    pod_gone: bool,
    _subscriptions: [Subscription; 3],
}

impl ContainerFiles {
    /// `None` for an object without this section.
    pub(super) fn new(
        detail: &ResourceDetail,
        window: &mut Window,
        cx: &mut Context<Inspector>,
    ) -> Option<Self> {
        let pod = area::target(detail, area::PODS)?;
        let containers: Vec<String> = model::containers(&detail.data).map(str::to_owned).collect();
        let picker = cx.new(|cx| {
            let first = (!containers.is_empty()).then(|| IndexPath::new(0));
            SelectState::new(choices(&containers), first, window, cx)
        });
        let path = cx.new(|cx| InputState::new(window, cx).default_value("/"));
        let inspector = cx.entity();
        let subscriptions = [
            cx.subscribe_in(&picker, window, |this, _, event, window, cx| {
                if let SelectEvent::Confirm(Some(name)) = event {
                    this.choose_file_container(name.to_string(), window, cx);
                }
            }),
            cx.subscribe_in(&path, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.read_typed_directory(window, cx);
                }
            }),
            // A new debug container shows up in the status while the detail is open.
            cx.observe_in(&inspector, window, |this, _, window, cx| {
                this.sync_file_containers(window, cx);
            }),
        ];
        Some(Self {
            pod,
            container: containers.first().cloned().unwrap_or_default(),
            containers,
            picker,
            path,
            opened: false,
            requested: String::new(),
            read: None,
            listing: None,
            failure: None,
            list_focus: cx.focus_handle().tab_stop(true),
            step: state::Step::Idle,
            problem: None,
            transfer: None,
            pod_gone: false,
            _subscriptions: subscriptions,
        })
    }

    /// The exact container to reach, or `None` when the Pod's identity or containers are unknown.
    fn target(&self) -> Option<ContainerFileTarget> {
        Some(ContainerFileTarget {
            cluster_context: self.pod.cluster.clone(),
            namespace: self.pod.namespace.clone()?,
            pod_name: self.pod.name.clone(),
            pod_uid: self.pod.uid.clone()?,
            container: Some(self.container.clone()).filter(|name| !name.is_empty())?,
        })
    }

    /// Another Pod has the name now.
    fn replaced(&self, detail: &ResourceDetail) -> bool {
        let opened = self.pod.uid.as_ref();
        self.pod_gone || live_uid(detail).is_some_and(|live| opened.is_some_and(|uid| *uid != live))
    }
}

fn choices(containers: &[String]) -> SearchableVec<SharedString> {
    let names: Vec<SharedString> = containers.iter().cloned().map(Into::into).collect();
    SearchableVec::new(names)
}

/// The section state of the open detail.
fn open(detail: &mut Detail) -> Option<&mut ContainerFiles> {
    match detail {
        Detail::Ready(detail) => detail.container_files.as_mut(),
        _ => None,
    }
}

impl Inspector {
    /// Runs when the Details tab opens on the object, and when the user returns to it. A read runs
    /// a command in the container, so the first one waits for "Browse files".
    pub(super) fn load_container_files(&mut self, _cx: &mut Context<Self>) {}

    pub(super) fn container_files_section(
        &self,
        detail: &ResourceDetail,
        pane_width: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let files = detail.container_files.as_ref()?;
        Some(area::section(
            "Container files",
            view::section(self, detail, files, pane_width, cx),
        ))
    }
}
