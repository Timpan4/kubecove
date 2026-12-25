//! The profile section of the Details tab, mirroring `ResourceProfile.svelte`: what a bundled
//! profile shows of a custom kind, or which profiled objects lead to a workload.
//!
//! The read belongs to the open detail, so closing it or opening another object cancels the read.

mod model;

use super::Inspector;
use super::delivery_trace::{live_uid, zoned_timestamp};
use super::detail::{Detail, DetailTab, ResourceDetail};
use super::friendly_error;
use super::overlay_motion::Tooltip;
use super::request::Query;
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Tokens};
use crate::ui;
use gpui_kit::{AnyElement, Context, Div, SharedString, div, prelude::*, px};
use kubecove_lib::models::{ProfileTarget, ResourceProfile};
use model::{Open, Row};
pub(super) use model::{needs_attention, sentence};
use std::collections::BTreeSet;

pub(super) struct Profile {
    target: ProfileTarget,
    query: Query<Option<ResourceProfile>>,
    /// A change arrived while a read ran or another tab was open, so it must be read again.
    stale: bool,
}

impl Profile {
    /// Read by the UID the user opened, or by the details read's when the opened row had none.
    /// `disabled` names the profiles that are off.
    pub(super) fn new(detail: &ResourceDetail, disabled: &BTreeSet<String>) -> Option<Self> {
        let uid = detail.listed_uid.clone().or_else(|| live_uid(detail));
        Some(Self {
            target: model::target(&detail.data.summary, uid, disabled)?,
            query: Query::default(),
            stale: true,
        })
    }

    pub(super) fn data(&self) -> Option<&ResourceProfile> {
        self.query.data()?.as_ref()
    }

    /// Whether it may describe the object with `uid`. A replaced object keeps its profile.
    pub(super) fn describes(&self, uid: Option<&str>) -> bool {
        let opened = self.target.uid.as_deref();
        opened.is_none() || uid.is_none() || opened == uid
    }
}

impl Inspector {
    /// Marks the profile stale after a change to the open object, and reads it while it shows.
    pub(super) fn refresh_profile(&mut self, cx: &mut Context<Self>) {
        if let Detail::Ready(detail) = &mut self.detail
            && let Some(profile) = &mut detail.profile
        {
            profile.stale = true;
        }
        self.load_profile(cx);
    }

    /// Reads a stale profile while the Details tab shows it. One read runs at a time.
    pub(super) fn load_profile(&mut self, cx: &mut Context<Self>) {
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        let context = detail.data.summary.cluster.clone();
        let shown = detail.tab == DetailTab::Details;
        let Some(profile) = &mut detail.profile else {
            return;
        };
        if !shown || !profile.stale || profile.query.fetching() {
            return;
        }
        profile.stale = false;
        let read = self.timings.measure(
            "get_resource_profile",
            self.backend
                .resource_profile(context, profile.target.clone()),
        );
        profile.query.start(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                // The detail owns this read, so it only settles the detail that started it.
                if let Detail::Ready(detail) = &mut this.detail
                    && let Some(profile) = &mut detail.profile
                {
                    profile.query.settle(result);
                }
                this.load_profile(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The section, or `None` until there is something to say. Most kinds have no profile.
    pub(super) fn profile_section(
        &self,
        detail: &ResourceDetail,
        stacked: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let query = &detail.profile.as_ref()?.query;
        let profile = query.data().and_then(Option::as_ref);
        let error = query.failure().or(query.refresh_error());
        if profile.is_none() && error.is_none() {
            return None;
        }
        let title = match profile {
            Some(profile) => profile.title.clone(),
            None if detail.data.summary.dynamic == Some(true) => "Profile".to_owned(),
            None => "Related objects".to_owned(),
        };
        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::border())
            .bg(Tokens::background().opacity(0.7))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .min_h(px(28.))
                    .child(
                        ui::muted(ui::caps(&title, 12.))
                            .min_w_0()
                            .id("profile-title")
                            .test_support()
                            .aria_label(title.clone()),
                    )
                    .child(div().flex_1())
                    .child(refresh_button(&title, query.fetching(), cx)),
            );
        if let Some(error) = error {
            let verb = if profile.is_some() { "refresh" } else { "load" };
            let fallback = format!("Failed to {verb} {title}");
            section = section.child(self.app_error_failure(
                "profile-error",
                error,
                friendly_error::Context {
                    operation: Some(friendly_error::Operation::Details),
                    fallback_title: Some(&fallback),
                    compact: profile.is_some(),
                    ..Default::default()
                },
                cx,
            ));
        }
        if let Some(profile) = profile {
            let timezone = self.persisted.preferences.timestamp_timezone;
            let rows = model::rows(profile, timezone);
            let last = rows.len().saturating_sub(1);
            section =
                section
                    .children(
                        profile.fallback.iter().map(|text| {
                            line(ui::xs(text.clone()), "profile-fallback".into(), text)
                        }),
                    )
                    .when(!rows.is_empty(), |section| {
                        section.child(div().flex().flex_col().children(
                            rows.iter().enumerate().map(|(index, row)| {
                                profile_row(index, row, stacked, cx).when(index < last, |row| {
                                    row.border_b_1().border_color(Tokens::border())
                                })
                            }),
                        ))
                    })
                    .children(profile.notes.iter().enumerate().map(|(index, note)| {
                        let id = format!("profile-note:{index}").into();
                        line(ui::muted(ui::xs(note.clone())), id, note)
                    }))
                    .child(ui::muted(ui::xs(format!(
                        "Read {}",
                        zoned_timestamp(&profile.read_at, timezone)
                    ))));
        }
        Some(section.into_any_element())
    }
}

fn line(text: Div, id: SharedString, label: &str) -> impl IntoElement {
    text.w_full()
        .min_w_0()
        .id(id)
        .test_support()
        .aria_label(label.to_owned())
}

fn refresh_button(title: &str, fetching: bool, cx: &mut Context<Inspector>) -> impl IntoElement {
    ui::ghost_icon_spinning("refresh-cw", 24., 14., fetching)
        .id("profile-refresh")
        .test_support()
        .aria_label(format!("Refresh {title}"))
        .when(!fetching, |button| {
            button
                .cursor_pointer()
                .hover(|button| button.bg(Tokens::muted().opacity(0.5)))
                .on_click(cx.listener(|this, _, _, cx| this.refresh_profile(cx)))
        })
}

fn open_button(index: usize, open: &Open, cx: &mut Context<Inspector>) -> impl IntoElement {
    let label = open.label.clone();
    let resource = open.resource.clone();
    ui::ghost_icon("external-link", 24., 14.)
        .id(SharedString::from(format!("profile-open:{index}")))
        .test_support()
        .aria_label(label.clone())
        .cursor_pointer()
        .hover(|button| button.bg(Tokens::muted().opacity(0.5)))
        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.open_resource_on(resource.clone(), None, window, cx)
        }))
}

/// `grid grid-cols-[7rem_minmax(0,1fr)]`, or one column in a narrow panel.
fn profile_row(index: usize, row: &Row, stacked: bool, cx: &mut Context<Inspector>) -> Div {
    let described = row
        .value
        .iter()
        .chain(row.badges.iter().map(|(label, _)| label))
        .chain(&row.note);
    let label = ui::muted(ui::xs(row.label.clone()));
    let value = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(4.))
                .when(row.value.is_none(), |line| line.flex_wrap())
                .children(
                    row.value
                        .clone()
                        .map(|value| ui::semibold(ui::xs(value)).font_family(MONO).min_w_0()),
                )
                .children(
                    row.badges
                        .iter()
                        .map(|(label, tone)| ui::status_badge(*tone, label.clone()).flex_none()),
                )
                .children(row.open.as_ref().map(|open| open_button(index, open, cx))),
        )
        .children(
            row.note
                .clone()
                .map(|note| ui::muted(ui::xs(note)).w_full().min_w_0()),
        )
        .id(SharedString::from(format!("profile-row:{index}")))
        .test_support()
        .aria_label(row.label.clone())
        .aria_description(described.map(String::as_str).collect::<Vec<_>>().join("\n"));
    div()
        .flex()
        .py(px(6.))
        .when(stacked, |row| row.flex_col())
        .when(!stacked, |row| row.gap(px(8.)))
        .child(if stacked {
            label
        } else {
            label.w(px(112.)).flex_none()
        })
        .child(value)
}
