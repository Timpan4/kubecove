//! Header app-update control, mirroring `UpdateStatusButton.svelte`. It shows
//! the same update state that Settings uses (`updates.rs`).

use super::Inspector;
use super::controls::{Variant, button};
use super::overlay_motion::Overlay;
use super::updates::Install;
use crate::backend::UpdateStatus;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{
    AnimationExt, AnyElement, App, Context, Div, FocusHandle, SharedString, deferred, div,
    prelude::*, px,
};
use std::{cell::Cell, rc::Rc};

/// Whether the popover is open, and the version it last opened for. As on the
/// web, a version opens the popover once, and closing it keeps it closed.
pub(super) struct PanelState {
    pub(super) open: bool,
    /// It opened by itself, so it leaves the keyboard where the user has it.
    pub(super) offered: bool,
    /// Contains focus while it is inside the popover.
    pub(super) focus: FocusHandle,
    auto_opened: Option<String>,
    /// The download bar while the popover shows it.
    fill: Rc<Cell<Option<Fill>>>,
}

/// The download bar's width as a share of its track: where its transition
/// started, where it ends, and what the last frame drew.
#[derive(Clone, Copy)]
struct Fill {
    from: f32,
    to: f32,
    shown: f32,
}

impl PanelState {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            open: false,
            offered: false,
            focus: cx.focus_handle(),
            auto_opened: None,
            fill: Rc::default(),
        }
    }

    /// The download bar with the web's `transition-[width]`: a new width starts
    /// from the width shown. The first width a popover shows appears at once,
    /// as a mounted element has nothing to transition from.
    fn download_fill(&self, to: f32) -> impl IntoElement + use<> {
        let fill = self.fill.clone();
        let state = match fill.get() {
            Some(state) if state.to == to => state,
            Some(state) => Fill {
                from: state.shown,
                to,
                shown: state.shown,
            },
            None => Fill {
                from: to,
                to,
                shown: to,
            },
        };
        fill.set(Some(state));
        div().h_full().bg(Tokens::primary()).with_animation(
            // A new target is a new animation, so it starts from its beginning.
            ("update-download-fill", (to * 100.).round() as usize),
            crate::motion::Timing::TRANSITION.animation(),
            move |bar, progress| {
                let shown = state.from + (state.to - state.from) * progress;
                fill.set(Some(Fill { shown, ..state }));
                bar.w(gpui_kit::relative(shown))
            },
        )
    }
}

impl Inspector {
    /// Opens the popover for a newly available version that the user has not dismissed.
    pub(super) fn offer_available_update(&mut self) {
        let Some(version) = self.available_version() else {
            return;
        };
        let dismissed =
            self.persisted.updates.dismissed_version.as_deref() == Some(version.as_str());
        let auto_opened = self.update_panel.auto_opened.as_deref() == Some(version.as_str());
        if !dismissed && !auto_opened {
            // One that the user has open keeps Tab inside.
            self.update_panel.offered |= !self.update_panel.open;
            self.update_panel.open = true;
            self.update_panel.auto_opened = Some(version);
        }
    }

    fn available_version(&self) -> Option<String> {
        match &self.updates.status {
            UpdateStatus::Available(update) => Some(update.version.clone()),
            _ => None,
        }
    }

    pub(super) fn close_update_panel(&mut self) {
        self.update_panel.open = false;
        self.update_panel.offered = false;
        if let Some(version) = self.available_version() {
            self.update_panel.auto_opened = Some(version);
        }
    }

    /// `dismissUpdate`: remembers the version across restarts and closes the popover.
    fn dismiss_update(&mut self, cx: &mut Context<Self>) {
        if let Some(version) = self.available_version() {
            self.persisted.updates.dismissed_version = Some(version);
            self.save_preferences(cx);
        }
        self.close_update_panel();
        cx.notify();
    }

    fn update_checking(&self) -> super::loading::Phase {
        self.loading
            .phase("update-check", self.updates.check.is_some())
    }

    fn update_tooltip(&self) -> &'static str {
        let state = &self.updates;
        if state.check.is_some() && self.update_checking().shown() {
            "Checking for updates"
        } else if state.error.is_some() {
            "Update check failed"
        } else if matches!(state.install, Install::Downloading { .. }) {
            "Downloading update"
        } else if matches!(state.install, Install::Installed { .. }) {
            "Restart to finish update"
        } else if self.available_version().is_some() {
            "Update available"
        } else {
            "Check for updates"
        }
    }

    /// The header button and its popover. Hidden when update checks are
    /// unavailable, as the web hides the button outside stable builds.
    pub(super) fn update_control(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.backend.updates_enabled() {
            return None;
        }
        let open = self.update_panel.open;
        if !open {
            self.update_panel.fill.set(None);
        }
        // `animate-spin` on the trigger's icon while the check indicator shows.
        let checking = self.updates.check.is_some() && self.update_checking().shown();
        let trigger = ui::ghost_icon_spinning("refresh-cw", 28., 14., checking)
            .id("header-update")
            .test_support()
            .aria_label(self.update_tooltip())
            .cursor_pointer()
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    if open {
                        this.close_update_panel();
                    } else {
                        this.update_panel.open = true;
                    }
                    cx.notify();
                }),
            )
            // The press above opens it for the pointer. Enter and Space arrive as a click.
            .on_click(
                cx.listener(move |this, event: &gpui_kit::ClickEvent, _, cx| {
                    if event.is_keyboard() {
                        this.update_panel.open = true;
                        this.update_panel.offered = false;
                        cx.notify();
                    }
                }),
            );
        let mut wrapper = div().relative().mr(px(4.)).child(trigger);
        // The dot marks an update to act on: offered, downloading, or waiting for its relaunch.
        if self.available_version().is_some() && self.updates.error.is_none() {
            wrapper = wrapper.child(
                div()
                    .absolute()
                    .top(px(4.))
                    .right(px(4.))
                    .size(px(8.))
                    .rounded_full()
                    .bg(Tokens::primary()),
            );
        }
        if let Some(shown) = self
            .overlay_motion
            .sample(Overlay::UpdateStatus, self.update_panel.open)
            .map(|shown| shown.takes_focus(!self.update_panel.offered))
        {
            wrapper = wrapper.child(
                deferred(
                    shown
                        .surface(
                            self.update_panel_card(cx)
                                .id("update-status-popover")
                                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                    this.close_update_panel();
                                    cx.notify();
                                }))
                                .occlude()
                                .absolute()
                                .top(px(36.))
                                .right_0()
                                .w(px(384.))
                                .shadow_lg(),
                        )
                        .focus_within(&self.update_panel.focus),
                )
                .with_priority(1),
            );
        }
        Some(wrapper.into_any_element())
    }

    fn update_panel_card(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.updates;
        let available = self.available_version();
        let offer = state.check.is_none() && state.offered().is_some();
        let mut current = format!("Current version {}", env!("CARGO_PKG_VERSION"));
        let title = match available {
            Some(version) if offer => format!("KubeCove {version} is available."),
            version => {
                if let Some(version) = version {
                    current.push_str(&format!(" → {version}"));
                }
                "App updates".to_owned()
            }
        };
        let header = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .size(px(36.))
                    .rounded(px(8.))
                    .bg(Tokens::muted())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui::icon(
                        if offer { "download" } else { "refresh-cw" },
                        20.,
                        Tokens::foreground(),
                    )),
            )
            .child(
                div()
                    .min_w_0()
                    .child(labelled(
                        ui::semibold(ui::text(title.clone(), 16., 24.)),
                        &title,
                    ))
                    .child(ui::muted(ui::xs(current))),
            );
        let last_checked = state
            .checked_at
            .as_deref()
            .unwrap_or("Not checked yet")
            .to_owned();
        let footer = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .pt(px(12.))
            .border_t_1()
            .border_color(Tokens::border())
            .child(ui::muted(ui::xs(format!("Last checked: {last_checked}"))))
            .child(
                button(Variant::Outline, 24., !state.can_check())
                    .id("header-update-check")
                    .test_support()
                    .aria_label("Check")
                    .child(ui::icon("refresh-cw", 14., Tokens::foreground()))
                    .child("Check")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.check_for_updates(window, cx)),
                    ),
            );
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::border())
            .bg(Tokens::surface2())
            .child(header)
            .child(self.update_body(cx))
            .child(footer)
    }

    fn update_body(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.updates;
        let body = div().flex().flex_col().gap(px(8.));
        if state.error.is_some()
            || state.check.is_some()
            || !matches!(state.install, Install::Downloading { .. })
        {
            self.update_panel.fill.set(None);
        }
        if let Some(error) = &state.error {
            return body
                .child(labelled(
                    ui::sm("Update check failed.").text_color(Tokens::destructive()),
                    "Update check failed.",
                ))
                .child(labelled(ui::xs(error.clone()), error));
        }
        if state.check.is_some() {
            if !self.update_checking().shown() {
                return body;
            }
            return body.child(labelled(
                ui::muted(ui::sm("Checking for updates...")),
                "Checking for updates...",
            ));
        }
        match &state.install {
            Install::NotStarted => {}
            Install::Downloading { progress, .. } => {
                let percent = progress.percent();
                let caption = match percent {
                    Some(percent) => format!("{percent}%"),
                    None => "Preparing installer".to_owned(),
                };
                // `width: ${downloadProgress ?? 12}%`: a short bar until the size is known.
                let filled = percent.map_or(0.12, |percent| percent as f32 / 100.);
                return body
                    .child(labelled(
                        ui::sm("Downloading update..."),
                        "Downloading update...",
                    ))
                    .child(
                        div()
                            .h(px(8.))
                            .rounded_full()
                            .overflow_hidden()
                            .bg(Tokens::muted())
                            .child(self.update_panel.download_fill(filled)),
                    )
                    .child(labelled(ui::muted(ui::xs(caption.clone())), &caption));
            }
            Install::Installed { error, .. } => {
                let mut body = body.gap(px(12.)).child(labelled(
                    ui::sm("Update installed. Restart KubeCove to finish."),
                    "Update installed. Restart KubeCove to finish.",
                ));
                if let Some(error) = error {
                    body = body.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(labelled(
                                ui::sm("Relaunch failed.").text_color(Tokens::destructive()),
                                "Relaunch failed.",
                            ))
                            .child(labelled(ui::muted(ui::xs(error.clone())), error)),
                    );
                }
                return body.child(
                    button(Variant::Default, 28., false)
                        .id("header-update-relaunch")
                        .test_support()
                        .aria_label("Relaunch")
                        .child(ui::icon("refresh-cw", 14., Tokens::primary_foreground()))
                        .child("Relaunch")
                        .on_click(cx.listener(|this, _, _, cx| this.relaunch_after_update(cx))),
                );
            }
        }
        match &state.status {
            UpdateStatus::Available(update) => {
                let mut body = body.gap(px(12.));
                if let Some(notes) = update
                    .notes
                    .as_deref()
                    .filter(|notes| !notes.trim().is_empty())
                {
                    body = body.child(release_notes(notes));
                }
                body.child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            button(Variant::Ghost, 28., false)
                                .id("header-update-later")
                                .test_support()
                                .aria_label("Later")
                                .child(ui::icon("x", 14., Tokens::foreground()))
                                .child("Later")
                                .on_click(cx.listener(|this, _, _, cx| this.dismiss_update(cx))),
                        )
                        .child(
                            button(Variant::Default, 28., false)
                                .id("header-update-install")
                                .test_support()
                                .aria_label("Install")
                                .child(ui::icon("download", 14., Tokens::primary_foreground()))
                                .child("Install")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.install_update(window, cx)
                                })),
                        ),
                )
            }
            status @ UpdateStatus::Unpublished => {
                let title = status.release_page_message().expect("release page status");
                body.child(labelled(ui::sm(title.clone()), &title)).child(
                    button(Variant::Default, 28., false)
                        .id("header-open-releases")
                        .test_support()
                        .aria_label("Open GitHub Releases")
                        .child("Open GitHub Releases")
                        .on_click(|_, _, cx| {
                            cx.open_url(kubecove_lib::desktop_release::RELEASES_URL)
                        }),
                )
            }
            UpdateStatus::UpToDate => body.child(labelled(
                ui::muted(ui::sm("KubeCove is up to date.")),
                "KubeCove is up to date.",
            )),
            UpdateStatus::Idle => body.child(labelled(
                ui::muted(ui::sm("Ready to check.")),
                "Ready to check.",
            )),
        }
    }
}

/// Gives a status line a test label with its visible text.
fn labelled(element: Div, text: &str) -> AnyElement {
    element
        .id(SharedString::from(format!("header-update-text:{text}")))
        .test_support()
        .aria_label(text.to_owned())
        .into_any_element()
}

// The feed is plain text. Recognize only the headings and bullets our changelog emits.
fn release_notes(notes: &str) -> impl IntoElement {
    let mut list = div().flex().flex_col().py(px(8.)).pr(px(8.));
    for (index, line) in notes
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .enumerate()
    {
        let (row, text) = if let Some(title) = line.strip_prefix("### ") {
            (
                ui::semibold(ui::muted(ui::xs(title.to_owned())))
                    .mt(px(if index == 0 { 0. } else { 12. }))
                    .mb(px(4.)),
                title,
            )
        } else if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            (
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .py(px(2.))
                    .child(
                        div()
                            .mt(px(8.))
                            .size(px(4.))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(Tokens::muted_foreground()),
                    )
                    .child(ui::text(item.to_owned(), 13., 20.).min_w_0()),
                item,
            )
        } else {
            (ui::text(line.to_owned(), 13., 20.), line)
        };
        list = list.child(
            row.id(("update-note", index))
                .test_support()
                .aria_label(text.to_owned()),
        );
    }
    div()
        .id("header-update-notes")
        .max_h(px(240.))
        .overflow_y_scroll()
        .border_t_1()
        .border_b_1()
        .border_color(Tokens::border())
        .child(list)
}
