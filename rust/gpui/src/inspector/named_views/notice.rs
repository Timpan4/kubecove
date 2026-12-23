//! What an opened view names but cannot show, as `named-view-notices.ts` words it.

use super::Inspector;
use crate::inspector::surface::small_button;
use crate::table_sort::{Column, Sort};
use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui;
use crate::workspaces::SavedKind;
use gpui_kit::{AnyElement, Context, Role, div, prelude::*, px};

impl Inspector {
    /// The scope never widens to make up for these, so each explains rows that are missing.
    fn named_view_notices(&self) -> Vec<String> {
        let Some(opened) = &self.named_views.active else {
            return Vec::new();
        };
        let question = &opened.view.question;
        let (_, missing) = opened.view.contexts(&self.workspace_contexts());
        let mut notices: Vec<_> = missing
            .iter()
            .map(|context| {
                format!(
                    "{}, so its resources are not shown.",
                    self.lost_context_reason(context)
                )
            })
            .collect();
        let shown = self
            .context_selection()
            .unwrap_or_else(|| self.workspace_contexts());
        let selected = self.selected_namespaces();
        for namespace in &selected {
            if !self.launcher.shows_namespace(namespace) {
                notices.push(format!(
                    "Namespace \"{namespace}\" is not in this workspace, so its resources are not shown."
                ));
                continue;
            }
            notices.extend(self.namespace_notice_for(namespace, &shown));
        }
        let limits = self.launcher.active_namespaces();
        if selected.is_empty() && !limits.is_empty() {
            notices.push(format!(
                "This workspace is limited to {}, so other namespaces are not shown.",
                limits.join(", ")
            ));
        }
        let custom_settled = self.live.catalog_loaded;
        for kind in &question.kinds {
            let SavedKind::Api(api) = kind else { continue };
            if !self.persisted.preferences.show_custom_resources {
                notices.push(format!(
                    "Custom Resources are off, so {} was not read.",
                    api.kind
                ));
            } else if custom_settled
                && self.live.discovery_warnings.is_empty()
                && !self
                    .live
                    .catalog
                    .iter()
                    .any(|served| crate::inspector::kind_selection::identity(served) == kind.key())
            {
                notices.push(format!("Kind {} was not found.", api.kind));
            }
        }
        if let Some(owner) = &question.git_ops_owner
            && self.filters.gitops_owner.as_ref() == Some(owner)
            && self.observation.settled()
            && self.observation.any_shown()
            && !self.filters.owners.iter().any(|(key, _)| key == owner)
        {
            notices.push("No row that was read has the saved GitOps owner.".into());
        }
        if opened.sort_lost
            && self.table_sort == Sort::default()
            && let Column::Printer(column) = &question.sort.column
        {
            notices.push(format!(
                "No row that was read has the column \"{}\", so rows are sorted by name.",
                column.name
            ));
        }
        notices
    }

    fn namespace_notice_for(&self, namespace: &str, contexts: &[String]) -> Option<String> {
        let names = |context: &String| self.observation.namespaces_for(context);
        if contexts.is_empty()
            || contexts
                .iter()
                .any(|context| names(context).iter().any(|item| item.name == namespace))
            || contexts
                .iter()
                .any(|context| self.observation.context_loading(context))
        {
            return None;
        }
        // Every cluster has namespaces, so an empty list is one that was not read.
        Some(
            if contexts.iter().any(|context| names(context).is_empty()) {
                format!(
                    "Namespace \"{namespace}\" could not be checked, because the namespace list could not be read."
                )
            } else {
                format!("Namespace \"{namespace}\" was not found.")
            },
        )
    }

    pub(in crate::inspector) fn named_view_notice(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let opened = self.named_views.active.as_ref()?;
        if self.page != super::Page::Resources {
            return None;
        }
        let notices = self.named_view_notices();
        let (icon, color, border) = if notices.is_empty() {
            ("bookmark", Tokens::muted_foreground(), Tokens::border())
        } else {
            (
                "triangle-alert",
                Palette::amber300(),
                Palette::amber500(0.3),
            )
        };
        let changed = self.named_view_changed(opened, cx);
        let title = format!("Opened from view \"{}\"", opened.view.name);
        let label = if changed {
            format!("{title} · modified")
        } else {
            title.clone()
        };
        let restore = changed.then(|| {
            let focus = self.named_view_button("named-view-restore", cx);
            small_button(None, "Restore view")
                .id("named-view-restore")
                .test_support()
                .role(Role::Button)
                .aria_label("Restore view")
                // Taller than the text line, which must not move the page when it appears.
                .my(px(-4.))
                .track_focus(&focus)
                .focus_visible(|style| style.border_color(Tokens::ring()))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| this.restore_named_view(window, cx)))
        });
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(4.))
                .px(px(12.))
                .py(px(8.))
                .rounded(px(8.))
                .border_1()
                .border_color(border)
                .text_color(color)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .min_w_0()
                        .child(ui::icon(icon, 14., color))
                        .child(
                            div()
                                .flex()
                                .gap(px(4.))
                                .min_w_0()
                                .id("named-view-notice")
                                .test_support()
                                .role(Role::Status)
                                .aria_label(label)
                                .child(ui::xs(title).min_w_0().truncate())
                                // Its own text, so a long name does not cut it off.
                                .children(changed.then(|| ui::xs("· modified").flex_none())),
                        )
                        .children(restore),
                )
                .children(notices.into_iter().enumerate().map(|(index, notice)| {
                    ui::xs(notice.clone())
                        .pl(px(22.))
                        .id(("named-view-notice-item", index))
                        .test_support()
                        .role(Role::Status)
                        .aria_label(notice)
                }))
                .into_any_element(),
        )
    }
}
