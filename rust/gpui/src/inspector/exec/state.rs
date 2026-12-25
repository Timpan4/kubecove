//! `ExecSessionTerminal.svelte`: each terminal owns its stream, identity and task.
use super::super::{Inspector, detail::Detail, request::InFlight};
use super::attach::{ExecStart, missing_shell};
use super::leave::LeaveDialog;
use super::pod_state::{PodState, PodTarget, details_uid};
use gpui_kit::{Context, FocusHandle, SharedString, Task, Window};
use kubecove_lib::models::*;
use std::num::NonZeroU16;

// `ExecSessionTerminal.svelte` DEFAULT_COLS/DEFAULT_ROWS. `execTerminal.ts` does
// not override xterm's documented scrollback default, 1000 rows.
pub(super) const COLS: u16 = 100;
pub(super) const ROWS: u16 = 32;
const SCROLLBACK: usize = 1000;

pub(super) struct ExecTab {
    pub key: usize,
    pub target: PodTarget,
    /// Checked once the session ended. `None` means not checked yet.
    pub pod_state: Option<PodState>,
    pub pod_check: Option<InFlight>,
    pub restarting: bool,
    /// The dock tab's own focus, apart from the terminal's.
    pub focus: FocusHandle,
    pub container: String,
    /// Empty for a tab that joined a debug container's own shell.
    pub command: Vec<String>,
    /// The container does not have the shell this tab asked for.
    pub no_shell: bool,
    pub phase: ExecPhase,
    /// Starts the session, then reads its messages until the channel closes. Dropping it
    /// drops the stream, which ends the session. `None` before the start and after Stop.
    pub stream: Option<InFlight>,
    pub error: Option<ExecError>,
    pub parser: super::reflow::Parser,
    pub selection: Option<super::selection::Selection>,
    pub lines: Vec<SharedString>,
    pub rendered: Vec<super::buffer::TerminalRow>,
    pub accessible: SharedString,
    pub cursor_visible: bool,
}

/// The terminal's failure, shown through `FriendlyError` as the web shows `error`.
/// Backend errors keep their kind; the web passes the text of stream errors alone.
#[derive(Clone)]
pub(super) struct ExecError {
    pub kind: Option<AppErrorKind>,
    pub message: String,
}
impl From<AppError> for ExecError {
    fn from(error: AppError) -> Self {
        Self {
            kind: Some(error.kind),
            message: error.message,
        }
    }
}
impl From<String> for ExecError {
    fn from(message: String) -> Self {
        Self {
            kind: None,
            message,
        }
    }
}
impl From<&str> for ExecError {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

/// The session behind one terminal. `ExecSessionTerminal.svelte` keeps the same
/// states as `sessionId` plus `PodExecSessionStatus | "stopped"`.
pub(super) enum ExecPhase {
    /// Waiting for the first layout to size the terminal.
    Pending(Box<ExecStart>),
    /// The start request runs; the backend has not named the session yet.
    Starting,
    Live(LiveExec),
    Stopping(String),
    Ended(ExecEnd),
}

pub(super) struct LiveExec {
    pub id: String,
    pub status: PodExecSessionStatus,
    pub input: Option<ExecInput>,
    pub resize: Option<super::resize::ExecResize>,
}

/// Guarded stdin: keystrokes queue here and one task writes them in order.
pub(super) struct ExecInput {
    sender: tokio::sync::mpsc::UnboundedSender<String>,
    _task: InFlight,
}

#[derive(Clone, Copy)]
pub(super) enum ExecEnd {
    Exited,
    Stopped,
    Error,
}

pub(in crate::inspector) struct ExecState {
    pub(super) custom: Option<super::custom::ExecCustomForm>,
    pub(super) tabs: Vec<ExecTab>,
    pub(super) active: Option<usize>,
    pub(super) next: usize,
    pub(super) focus: FocusHandle,
    pub(in crate::inspector) menu: bool,
    pub(super) composition: Option<String>,
    pub(super) leave: LeaveDialog,
    pub(super) bounds: Option<gpui_kit::Bounds<gpui_kit::Pixels>>,
    pub(super) drag: Option<super::drag::Drag>,
    pub(super) blink_task: Option<Task<()>>,
    /// Selects the cursor paint; xterm draws `cursorInactiveStyle` without focus.
    pub(super) focused: bool,
    _focus: [gpui_kit::Subscription; 2],
}
impl ExecState {
    pub(super) fn tab_stop_owned(&self, tab: &ExecTab) -> bool {
        tab.stop_pending()
            || matches!(&self.leave, LeaveDialog::Stopping { reviewed_tabs, .. } if reviewed_tabs.contains(&tab.key))
    }

    pub(super) fn can_control_tab(&self, key: usize) -> bool {
        self.tabs
            .iter()
            .find(|tab| tab.key == key)
            .is_some_and(|tab| !self.tab_stop_owned(tab))
    }

    pub(in crate::inspector) fn session_stop_owned(&self, id: &str) -> bool {
        if matches!(&self.leave, LeaveDialog::Stopping { reviewed_execs, .. } if reviewed_execs.contains(id))
        {
            return true;
        }
        self.tabs.iter().any(|tab| match &tab.phase {
            ExecPhase::Stopping(pending) => pending == id,
            ExecPhase::Live(live) => live.id == id && self.tab_stop_owned(tab),
            _ => false,
        })
    }

    pub(in crate::inspector) fn new(window: &mut Window, cx: &mut Context<Inspector>) -> Self {
        super::keys::bind(cx);
        // The handle is the tab stop: an element's `tab_index` applies only to a
        // handle the element creates, not to one it tracks.
        let focus = cx.focus_handle().tab_stop(true);
        let focus_changed = |focused| {
            move |this: &mut Inspector, _: &mut Window, cx: &mut Context<Inspector>| {
                this.exec.focused = focused;
                cx.notify();
            }
        };
        Self {
            custom: None,
            tabs: vec![],
            active: None,
            next: 0,
            _focus: [
                cx.on_focus_in(&focus, window, focus_changed(true)),
                cx.on_blur(&focus, window, focus_changed(false)),
            ],
            focus,
            menu: false,
            composition: None,
            leave: LeaveDialog::Closed,
            bounds: None,
            drag: None,
            blink_task: None,
            focused: false,
        }
    }
    pub(super) fn active(&self) -> Option<&ExecTab> {
        self.tabs.iter().find(|t| Some(t.key) == self.active)
    }
    pub(in crate::inspector) fn show(&mut self, key: usize) {
        if self.tabs.iter().any(|tab| tab.key == key) {
            self.active = Some(key);
        }
    }
    /// The dock moves here when its last log tab closes.
    pub(in crate::inspector) fn show_last(&mut self) {
        self.active = self.tabs.last().map(|tab| tab.key);
    }
    pub(in crate::inspector) fn active_focus(&self) -> Option<FocusHandle> {
        self.active().map(|tab| tab.focus.clone())
    }
    pub(in crate::inspector) fn focus_terminal(
        &self,
        window: &mut Window,
        cx: &mut Context<Inspector>,
    ) {
        window.focus(&self.focus, cx);
    }
    pub(in crate::inspector) fn terminal_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }
    fn session_tab(&self, session_id: &str) -> Option<usize> {
        self.tabs
            .iter()
            .find(|tab| tab.session_id() == Some(session_id))
            .map(|tab| tab.key)
    }
    /// Whether a terminal tab holds this live session.
    pub(in crate::inspector) fn has_session(&self, session_id: &str) -> bool {
        self.session_tab(session_id).is_some()
    }
    /// Makes the tab that holds this live session the active one. Returns
    /// false when no tab holds it.
    pub(in crate::inspector) fn show_session(&mut self, session_id: &str) -> bool {
        let tab = self.session_tab(session_id);
        if tab.is_some() {
            self.active = tab;
        }
        tab.is_some()
    }
    pub(in crate::inspector) fn clear(&mut self) {
        self.drag = None;
        self.blink_task = None;
        self.custom = None;
        self.tabs.clear();
        self.active = None;
        self.leave = LeaveDialog::Closed;
    }
}
impl ExecTab {
    pub(super) fn session_id(&self) -> Option<&str> {
        match &self.phase {
            ExecPhase::Live(live) => Some(&live.id),
            _ => None,
        }
    }
    pub(super) fn stop_pending(&self) -> bool {
        matches!(self.phase, ExecPhase::Stopping(_))
    }
    /// Whether leaving the view must stop this terminal first. The web asks only for
    /// tabs with a session id; a start in flight counts here too, so leaving never
    /// orphans the session it is about to name.
    pub(super) fn blocks_leave(&self) -> bool {
        !matches!(self.phase, ExecPhase::Ended(_))
    }
    /// The status text and dot of `ExecTab.svelte`.
    pub(super) fn status_label(&self) -> &'static str {
        match &self.phase {
            ExecPhase::Pending(_) | ExecPhase::Starting => "starting",
            ExecPhase::Live(live) => crate::live_sessions::exec_status(live.status),
            ExecPhase::Ended(ExecEnd::Exited) => "exited",
            ExecPhase::Stopping(_) | ExecPhase::Ended(ExecEnd::Stopped) => "stopped",
            ExecPhase::Ended(ExecEnd::Error) => "error",
        }
    }
    /// `stopSession`'s `ended("stopped", "stopping session")`: the tab shows stopped at once
    /// and stops reading input, and the caller stops the returned session. The stream stays
    /// open until that stop returns, because dropping it ends the process even when the
    /// backend stop would fail.
    pub(super) fn stopping(&mut self) -> Option<String> {
        let id = self.session_id()?.to_owned();
        self.phase = ExecPhase::Stopping(id.clone());
        self.note(if self.attached() {
            "detaching"
        } else {
            "stopping session"
        });
        Some(id)
    }
    /// `stopBackendSession`'s result for the session `stopping` returned. Success also
    /// clears an earlier stop failure. A failure tracks the session again, as the web
    /// restores `sessionId`, so the next Stop or leave tries again. Returns whether it stopped.
    pub(super) fn stop_returned(&mut self, id: String, result: Result<bool, AppError>) -> bool {
        let error: ExecError = match result {
            Ok(true) => {
                self.phase = ExecPhase::Ended(ExecEnd::Stopped);
                self.stream = None;
                self.error = None;
                self.output(if self.attached() {
                    "\x1b[2m[detached]\x1b[0m\r\n"
                } else {
                    "\x1b[2m[session stopped]\x1b[0m\r\n"
                });
                return true;
            }
            Ok(false) => "Stop failed; the session may still be running".into(),
            Err(error) => error.into(),
        };
        self.phase = ExecPhase::Live(LiveExec {
            id,
            status: PodExecSessionStatus::Error,
            input: None,
            resize: None,
        });
        self.error = Some(error);
        self.note("stop failed; the session may still be running");
        false
    }
    /// `writeln` of a dim bracketed note on its own line.
    fn note(&mut self, note: &str) {
        self.output(&format!("\r\n\x1b[2m[{note}]\x1b[0m\r\n"));
    }
    pub(super) fn refresh_view(&mut self) {
        if self
            .selection
            .is_some_and(|s| s.ordered().0.0 < self.parser.callbacks().discarded)
        {
            self.selection = None;
        }
        self.rendered =
            super::buffer::snapshot(self.parser.screen(), self.selection, self.viewport_start());
        self.lines = self.rendered.iter().map(|row| row.text.clone()).collect();
        self.accessible = self
            .lines
            .iter()
            .map(|s| s.as_ref())
            .collect::<Vec<_>>()
            .join("\n")
            .into();
    }
    /// The toolbar's Clear button, xterm `Terminal.clear()`.
    pub(super) fn clear(&mut self) {
        self.parser.clear();
        self.selection = None;
        self.refresh_view();
    }
    fn output(&mut self, data: &str) {
        let alternate = self.parser.screen().alternate_screen();
        // `execTerminal.ts` enables xterm's convertEol.
        for part in data.split_inclusive('\n') {
            if let Some(line) = part.strip_suffix('\n') {
                self.parser.process(line.as_bytes());
                self.parser.process(b"\r\n");
            } else {
                self.parser.process(part.as_bytes());
            }
        }
        if self.parser.screen().alternate_screen() != alternate {
            self.selection = None;
        }
        // Cache viewport rows only on output, never copy/reflow scrollback in render.
        self.refresh_view();
    }
    fn message(&mut self, event: PodExecSessionMessage) {
        let id = match &event {
            PodExecSessionMessage::Started { session_id, .. }
            | PodExecSessionMessage::Status { session_id, .. }
            | PodExecSessionMessage::Output { session_id, .. }
            | PodExecSessionMessage::Error { session_id, .. }
            | PodExecSessionMessage::Exited { session_id, .. }
            | PodExecSessionMessage::Stopped { session_id } => session_id,
        };
        if self.session_id() != Some(id.as_str()) {
            return;
        }
        if let PodExecSessionMessage::Output { data, .. } = &event {
            self.output(data);
            return;
        }
        let ExecPhase::Live(live) = &mut self.phase else {
            return;
        };
        match event {
            PodExecSessionMessage::Started { summary, .. } => live.status = summary.status,
            PodExecSessionMessage::Status { status, .. } => live.status = status,
            PodExecSessionMessage::Error { message, .. } => {
                self.no_shell = missing_shell(&self.command, &message);
                self.ended(ExecEnd::Error, &message);
                self.error = Some(message.into());
            }
            PodExecSessionMessage::Exited {
                exit_code, message, ..
            } => {
                self.no_shell =
                    message.is_some_and(|message| missing_shell(&self.command, &message));
                self.ended(
                    ExecEnd::Exited,
                    &exit_code.map_or_else(
                        || "exited".into(),
                        |code| format!("exited with code {code}"),
                    ),
                );
            }
            PodExecSessionMessage::Stopped { .. } => {
                self.ended(ExecEnd::Stopped, "session stopped")
            }
            PodExecSessionMessage::Output { .. } => {}
        }
    }
    /// `ended`: the session is over, so the tab stops reading input and writes `note`.
    fn ended(&mut self, end: ExecEnd, note: &str) {
        self.phase = ExecPhase::Ended(end);
        self.note(note);
    }
    /// The stream closed without a final message.
    fn stream_closed(&mut self) {
        self.stream = None;
        if let ExecPhase::Live(live) = &self.phase {
            self.phase = ExecPhase::Ended(match live.status {
                PodExecSessionStatus::Error => ExecEnd::Error,
                PodExecSessionStatus::Exited => ExecEnd::Exited,
                _ => ExecEnd::Stopped,
            });
        }
    }
}

impl Inspector {
    pub(super) fn start_exec(
        &mut self,
        container: String,
        command: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Detail::Ready(detail) = &self.detail else {
            return;
        };
        let resource = detail.data.summary.clone();
        if resource.kind != "Pod" || resource.namespace.is_none() || command.is_empty() {
            return;
        }
        let uid = details_uid(&detail.data)
            .map(str::to_owned)
            .or_else(|| detail.listed_uid.clone());
        self.open_exec_tab(PodTarget { resource, uid }, container, command, window, cx);
    }

    /// Starts a session in a new tab. An empty `command` joins the container's own shell.
    pub(super) fn open_exec_tab(
        &mut self,
        pod: PodTarget,
        container: String,
        command: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.exec_tab_for(pod, container, command, window, cx);
        self.exec.menu = false;
        self.exec.active = Some(tab.key);
        self.exec.tabs.push(tab);
        self.dock.active_logs = None;
        self.dock.collapsed = false;
        self.start_cursor_blink(cx);
        window.focus(&self.exec.focus, cx);
        cx.notify();
    }

    /// Replaces an ended session's tab in place. The caller checked that its Pod is current.
    pub(super) fn reopen_exec(&mut self, key: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.exec.tabs.iter().position(|tab| tab.key == key) else {
            return;
        };
        if self.exec.tabs[index].blocks_leave() {
            return;
        }
        let ended = &self.exec.tabs[index];
        let (target, container, command) = (
            ended.target.clone(),
            ended.container.clone(),
            ended.command.clone(),
        );
        // Every start has its own key, so an earlier approval never covers this one.
        let tab = self.exec_tab_for(target, container, command, window, cx);
        let restarted = tab.key;
        self.exec.tabs[index] = tab;
        if self.exec.active == Some(key) {
            self.exec.active = Some(restarted);
        }
        if self.exec.active != Some(restarted)
            || self.dock.collapsed
            || self.dock.active_logs.is_some()
        {
            // Only the visible terminal gets a layout, which otherwise starts the stream.
            self.begin_exec_stream(restarted, cx);
        }
    }

    fn exec_tab_for(
        &mut self,
        pod: PodTarget,
        container: String,
        command: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ExecTab {
        let resource = &pod.resource;
        let target = format!(
            "{}/{}/Pod/{}/container/{}",
            resource.cluster,
            resource.namespace.as_deref().unwrap_or_default(),
            resource.name,
            if container.is_empty() {
                "<default>"
            } else {
                &container
            }
        );
        let terminal_size = PodExecTerminalSize {
            cols: COLS,
            rows: ROWS,
        };
        let kubeconfig_env_var = self.session_env_var();
        let start = if command.is_empty() {
            ExecStart::attach(&pod, &container, terminal_size, kubeconfig_env_var)
        } else {
            ExecStart::Exec(PodExecSessionRequest {
                cluster_context: resource.cluster.clone(),
                kubeconfig_env_var,
                namespace: resource.namespace.clone().unwrap_or_default(),
                pod_name: resource.name.clone(),
                pod_uid: pod.uid.clone(),
                container: (!container.is_empty()).then(|| container.clone()),
                command: command.clone(),
                stdin: true,
                tty: true,
                terminal_size,
                confirmation: PodExecConfirmation {
                    acknowledged: true,
                    target: target.clone(),
                    command: crate::live_sessions::exec_command(&command),
                },
            })
        };
        let key = self.exec.next;
        // Fit before printing the start notice so a subsequent shrink cannot truncate it.
        let width = super::super::resources::main_width(window);
        let cols = super::resize::terminal_columns(width, window).unwrap_or(COLS);
        self.exec.next += 1;
        let mut tab = ExecTab {
            key,
            target: pod,
            pod_state: None,
            pod_check: None,
            restarting: false,
            focus: cx.focus_handle().tab_stop(true),
            container,
            command,
            no_shell: false,
            phase: ExecPhase::Ended(ExecEnd::Stopped),
            stream: None,
            error: None,
            parser: super::reflow::Parser::new_with_callbacks(
                NonZeroU16::new(ROWS).unwrap(),
                NonZeroU16::new(cols).unwrap(),
                SCROLLBACK,
                Default::default(),
            ),
            selection: None,
            lines: vec![],
            rendered: vec![],
            accessible: "".into(),
            cursor_visible: true,
        };
        let starting = if tab.attached() {
            "Attaching to".to_owned()
        } else {
            format!("Starting {} on", tab.command.join(" "))
        };
        tab.output(&format!("\x1b[2m{starting} {target}\x1b[0m\r\n\r\n"));
        tab.phase = ExecPhase::Pending(Box::new(start));
        tab
    }

    fn start_cursor_blink(&mut self, cx: &mut Context<Self>) {
        if self.exec.blink_task.is_none() {
            self.exec.blink_task = Some(cx.spawn(async move |this, cx| {
                loop {
                    // xterm DomRenderer's 1s step-end animation changes at 50%.
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(500))
                        .await;
                    if !this
                        .update(cx, |this, cx| {
                            if this.exec.tabs.is_empty() {
                                return false;
                            }
                            if let Some(tab) = this
                                .exec
                                .tabs
                                .iter_mut()
                                .find(|t| Some(t.key) == this.exec.active)
                            {
                                tab.cursor_visible = !tab.cursor_visible;
                                cx.notify();
                            }
                            true
                        })
                        .unwrap_or(false)
                    {
                        break;
                    }
                }
            }));
        }
    }

    pub(super) fn begin_exec_stream(&mut self, key: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.exec.tabs.iter_mut().find(|t| t.key == key) else {
            return;
        };
        let mut request = match std::mem::replace(&mut tab.phase, ExecPhase::Starting) {
            ExecPhase::Pending(request) => request,
            phase => {
                tab.phase = phase;
                return;
            }
        };
        let (rows, cols) = tab.parser.screen().size();
        request.resize(PodExecTerminalSize {
            cols: cols.get(),
            rows: rows.get(),
        });
        let read = request.open(self.backend.as_ref());
        let stream = cx.spawn(async move |this, cx| match read.await {
            Ok(mut stream) => {
                let id = stream.summary.id.clone();
                let alive = this
                    .update(cx, |this, cx| {
                        let Some(tab) = this.exec.tabs.iter_mut().find(|t| t.key == key) else {
                            return false;
                        };
                        tab.phase = ExecPhase::Live(LiveExec {
                            id,
                            status: stream.summary.status,
                            input: None,
                            resize: None,
                        });
                        this.open_exec_input(key, cx);
                        this.send_exec_resize(key, cx);
                        this.load_sessions(cx);
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    return;
                }
                while let Some(event) = stream.messages.recv().await {
                    let alive = this
                        .update(cx, |this, cx| {
                            let Some(tab) = this.exec.tabs.iter_mut().find(|t| t.key == key) else {
                                return false;
                            };
                            tab.message(event);
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !alive {
                        break;
                    }
                    // A buffered output burst must yield so view closure can cancel it.
                    tokio::task::yield_now().await;
                }
                let _ = this.update(cx, |this, cx| {
                    if let Some(tab) = this.exec.tabs.iter_mut().find(|t| t.key == key) {
                        tab.stream_closed();
                    }
                    this.attached_shell_ended(key, cx);
                    this.load_sessions(cx);
                    cx.notify();
                });
            }
            Err(error) => {
                let _ = this.update(cx, |this, cx| {
                    if let Some(tab) = this.exec.tabs.iter_mut().find(|t| t.key == key) {
                        tab.stream = None;
                        tab.phase = ExecPhase::Ended(ExecEnd::Error);
                        tab.no_shell = missing_shell(&tab.command, &error.message);
                        tab.error = Some(error.into());
                    }
                    this.attached_shell_ended(key, cx);
                    cx.notify();
                });
            }
        });
        tab.stream = Some(stream.into());
        cx.notify();
    }

    pub(super) fn exec_input(&mut self, data: String, cx: &mut Context<Self>) {
        let Some(tab) = self
            .exec
            .tabs
            .iter_mut()
            .find(|t| Some(t.key) == self.exec.active)
        else {
            return;
        };
        if let ExecPhase::Live(LiveExec {
            input: Some(input), ..
        }) = &tab.phase
        {
            let _ = input.sender.send(data);
        }
        tab.parser.screen_mut().set_scrollback(0);
        tab.selection = None;
        tab.refresh_view();
        cx.notify();
    }
    fn open_exec_input(&mut self, key: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.exec.tabs.iter_mut().find(|t| t.key == key) else {
            return;
        };
        let ExecPhase::Live(live) = &mut tab.phase else {
            return;
        };
        let id = live.id.clone();
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let backend = self.backend.clone();
        let task = cx.spawn(async move |this, cx| {
            while let Some(data) = receiver.recv().await {
                if let Err(error) = backend.exec_input(id.clone(), data).await {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(tab) = this.exec.tabs.iter_mut().find(|t| t.key == key) {
                            tab.error = Some(error.into());
                        }
                        cx.notify();
                    });
                    break;
                }
            }
        });
        live.input = Some(ExecInput {
            sender,
            _task: task.into(),
        });
    }
    pub(super) fn stop_exec_tab(&mut self, key: usize, cx: &mut Context<Self>) {
        // The leave task owns every reviewed stop, including undispatched tabs.
        if !self.exec.can_control_tab(key) {
            return;
        }
        let Some(tab) = self.exec.tabs.iter_mut().find(|t| t.key == key) else {
            return;
        };
        let Some(id) = tab.stopping() else {
            return;
        };
        let read = self.backend.stop_exec(id.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(tab) = this.exec.tabs.iter_mut().find(|t| t.key == key) {
                    tab.stop_returned(id, result);
                }
                this.load_sessions(cx);
                cx.notify();
            });
        })
        .detach();
    }
    pub(in crate::inspector) fn close_exec(&mut self, key: usize, cx: &mut Context<Self>) {
        if !self.exec.can_control_tab(key) {
            return;
        }
        let Some(index) = self.exec.tabs.iter().position(|t| t.key == key) else {
            return;
        };
        self.exec.tabs.remove(index);
        if self.exec.tabs.is_empty() {
            self.exec.blink_task = None;
        }
        if self.exec.active == Some(key) {
            // A held selection must not scroll the tab that takes its place.
            self.exec.drag = None;
            if self.dock.active_logs.is_none() && index == self.exec.tabs.len() {
                self.dock.active_logs = self.dock.logs.first().map(|tab| tab.logs.id);
            }
            self.exec.active = self
                .exec
                .tabs
                .get(index)
                .or_else(|| index.checked_sub(1).and_then(|i| self.exec.tabs.get(i)))
                .map(|t| t.key);
        }
        self.load_sessions(cx);
        cx.notify();
    }
}
