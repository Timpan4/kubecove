//! The Resource profiles section of Settings, mirroring `ProfileSettings.svelte`: a switch for each
//! bundled profile, and a check of what the open context has of the reads it needs.

use super::Inspector;
use super::controls::{Variant, button};
use super::delivery_trace::zoned_timestamp;
use super::friendly_error;
use super::request::Query;
use super::resource_profile::sentence;
use super::settings_page::{Observed, switch};
use crate::settings::Row;
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Tokens};
use crate::ui::{self, Tone};
use gpui_kit::{AnyElement, Context, Div, SharedString, div, prelude::*, px};
use kubecove_lib::models::{
    ProfileCompatibility, ProfileRead, ProfileReadState, ProfileSummary, ProfileSupport,
};
use std::collections::BTreeMap;

/// Named namespaces in the scope line. More are counted.
const MAX_NAMED: usize = 3;

#[derive(Default)]
pub(super) struct ProfileSettings {
    catalog: Query<Vec<ProfileSummary>>,
    /// The last check of each profile, by its id.
    checks: BTreeMap<String, Query<ProfileCompatibility>>,
}

impl Inspector {
    /// Reads the catalog, and forgets checks that may be of another context.
    pub(super) fn load_profile_settings(&mut self, cx: &mut Context<Self>) {
        let read = self.timings.measure(
            "list_resource_profiles",
            self.backend.resource_profile_catalog(),
        );
        let profiles = &mut self.settings.profiles;
        profiles.checks.clear();
        profiles.catalog.start(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.settings.profiles.catalog.settle(result);
                cx.notify();
            });
        }));
    }

    /// Settings closed the open object, so the next one it opens reads with the new choice.
    fn toggle_resource_profile(&mut self, id: String, cx: &mut Context<Self>) {
        let disabled = &mut self.persisted.disabled_profiles;
        if !disabled.remove(&id) {
            disabled.insert(id);
        }
        self.save_preferences(cx);
    }

    fn check_resource_profile(&mut self, id: String, cx: &mut Context<Self>) {
        let read = self.timings.measure(
            "preview_resource_profile",
            self.backend.preview_resource_profile(
                self.scope.context.clone(),
                id.clone(),
                self.workspace_namespaces(),
            ),
        );
        let checked = id.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(check) = this.settings.profiles.checks.get_mut(&checked) {
                    check.settle(result);
                }
                cx.notify();
            });
        });
        self.settings
            .profiles
            .checks
            .entry(id)
            .or_default()
            .start(task);
        cx.notify();
    }

    pub(super) fn profile_settings(&self, row: &'static Row, cx: &mut Context<Self>) -> AnyElement {
        let catalog = &self.settings.profiles.catalog;
        let scope = self.profile_check_scope();
        div()
            .id(SharedString::from(format!("setting-row:{}", row.title)))
            .test_support()
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::border())
            .bg(Tokens::card())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(ui::medium(ui::sm(row.title)))
                    .child(ui::muted(ui::xs(row.description)))
                    .child(
                        ui::muted(ui::xs(scope.clone()))
                            .id("settings-profile-scope")
                            .test_support()
                            .aria_label(scope),
                    ),
            )
            .children(catalog.failure().map(|error| {
                div().mt(px(12.)).child(self.app_error_failure(
                    "settings-profiles-error",
                    error,
                    friendly_error::Context {
                        fallback_title: Some("Resource profiles failed to load"),
                        compact: true,
                        ..Default::default()
                    },
                    cx,
                ))
            }))
            .children(
                catalog
                    .data()
                    .into_iter()
                    .flatten()
                    .map(|profile| self.profile_entry(profile, cx)),
            )
            .into_any_element()
    }

    /// Says which context a check asks before the user starts one.
    fn profile_check_scope(&self) -> String {
        if !self.workspace_open() || self.scope.context.is_empty() {
            return "Open a workspace to check a profile against its context.".to_owned();
        }
        let namespaces = self.workspace_namespaces();
        let named = match namespaces.len() {
            0 => "all namespaces".to_owned(),
            1 => format!("namespace {}", namespaces[0]),
            2..=MAX_NAMED => format!("namespaces {}", namespaces.join(", ")),
            count => format!("{count} namespaces"),
        };
        format!("Checks use {}, {named}.", self.scope.context)
    }

    fn profile_entry(&self, profile: &ProfileSummary, cx: &mut Context<Self>) -> AnyElement {
        let ProfileSummary {
            id,
            title,
            api_versions,
            kind,
        } = profile;
        let on = !self.persisted.disabled_profiles.contains(id);
        let check = self.settings.profiles.checks.get(id);
        let can_check = self.workspace_open() && !self.scope.context.is_empty();
        let toggled = id.clone();
        div()
            .id(SharedString::from(format!("settings-profile:{id}")))
            .test_support()
            .aria_label(title.clone())
            .flex()
            .flex_col()
            .gap(px(8.))
            .mt(px(12.))
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::border())
            .bg(Tokens::background())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(ui::medium(ui::xs(title.clone())))
                            .child(
                                ui::muted(ui::xs(format!("{kind} in {}", api_versions.join(", "))))
                                    .font_family(MONO),
                            ),
                    )
                    .children(can_check.then(|| {
                        let fetching = check.is_some_and(Query::fetching);
                        check_button(id.clone(), title, fetching, cx)
                    }))
                    .child(switch(title.clone(), on).on_click(cx.listener(
                        move |this, _, _, cx| this.toggle_resource_profile(toggled.clone(), cx),
                    ))),
            )
            .children(
                check
                    .and_then(|check| check.failure().or(check.refresh_error()))
                    .map(|error| {
                        self.app_error_failure(
                            "settings-profile-error",
                            error,
                            friendly_error::Context {
                                fallback_title: Some("The profile could not be checked"),
                                compact: true,
                                ..Default::default()
                            },
                            cx,
                        )
                    }),
            )
            .children(
                check
                    .and_then(Query::data)
                    .map(|checked| self.profile_check(checked)),
            )
            .into_any_element()
    }

    fn profile_check(&self, checked: &ProfileCompatibility) -> Div {
        let id = &checked.id;
        let (support, tone) = support_badge(checked.support);
        let timezone = self.persisted.preferences.timestamp_timezone;
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.))
                    .child(ui::status_badge(tone, support))
                    .child(ui::xs(checked.summary.clone()).flex_1().min_w_0())
                    .id(SharedString::from(format!("settings-profile-support:{id}")))
                    .test_support()
                    .aria_label(support)
                    .aria_description(checked.summary.clone()),
            )
            .children((!checked.served_versions.is_empty()).then(|| {
                ui::muted(ui::xs(format!(
                    "Served here: {}",
                    checked.served_versions.join(", ")
                )))
            }))
            .when(!checked.reads.is_empty(), |body| {
                let last = checked.reads.len() - 1;
                body.child(
                    div()
                        .flex()
                        .flex_col()
                        .children(checked.reads.iter().enumerate().map(|(index, read)| {
                            read_row(id, index, read).when(index < last, |row| {
                                row.border_b_1().border_color(Tokens::border())
                            })
                        })),
                )
            })
            .children(
                checked
                    .notes
                    .iter()
                    .map(|note| ui::muted(ui::xs(note.clone()))),
            )
            .child(ui::muted(ui::xs(format!(
                "Checked {} {}",
                checked.cluster,
                zoned_timestamp(&checked.checked_at, timezone)
            ))))
    }
}

fn check_button(id: String, title: &str, fetching: bool, cx: &mut Context<Inspector>) -> Observed {
    button(Variant::Outline, 28., fetching)
        .id(SharedString::from(format!("settings-profile-check:{id}")))
        .test_support()
        .aria_label(format!("Check {title}"))
        .child(if fetching { "Checking" } else { "Check" })
        .when(!fetching, |button| {
            button.on_click(
                cx.listener(move |this, _, _, cx| this.check_resource_profile(id.clone(), cx)),
            )
        })
}

fn read_row(id: &str, index: usize, read: &ProfileRead) -> Observed {
    let (state, tone) = match read.state {
        ProfileReadState::Allowed => ("Allowed", Tone::Success),
        ProfileReadState::Denied => ("Denied", Tone::Warning),
        ProfileReadState::NotServed => ("Not served", Tone::Neutral),
        ProfileReadState::Unknown => ("Not checked", Tone::Warning),
    };
    let note = read.message.as_deref().map(sentence);
    let described = note
        .as_deref()
        .map_or_else(|| state.to_owned(), |note| format!("{state}\n{note}"));
    div()
        .id(SharedString::from(format!(
            "settings-profile-read:{id}:{index}"
        )))
        .test_support()
        .aria_label(read.permission.clone())
        .aria_description(described)
        .flex()
        .items_start()
        .gap(px(8.))
        .py(px(6.))
        .child(
            ui::muted(ui::xs(read.label.clone()))
                .w(px(144.))
                .flex_none(),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(ui::xs(read.permission.clone()).font_family(MONO))
                .children(note.map(|note| ui::muted(ui::xs(note)))),
        )
        .child(ui::status_badge(tone, state))
}

fn support_badge(support: ProfileSupport) -> (&'static str, Tone) {
    match support {
        ProfileSupport::Ready => ("Ready", Tone::Success),
        ProfileSupport::Partial => ("Partly readable", Tone::Warning),
        ProfileSupport::NotServed => ("No CRD", Tone::Neutral),
        ProfileSupport::VersionMismatch => ("Version not covered", Tone::Warning),
        ProfileSupport::Unknown => ("Not checked", Tone::Warning),
    }
}
