//! An editable field with suggestions from the current workspace's existing reads.
use crate::inspector::Inspector;
use gpui_kit::component::{
    IconName, Sizable,
    button::Button,
    input::{Input, InputState},
    menu::{DropdownMenu, PopupMenuItem},
};
use gpui_kit::{App, Context, Div, Entity, Window, div, prelude::*, px};
use kubecove_lib::models::ResourceSummary;
use std::collections::BTreeSet;

pub(in crate::inspector) fn field(
    input: &Entity<InputState>,
    id: &'static str,
    label: &'static str,
    options: impl Fn(&Inspector, &App) -> Vec<String> + Copy + 'static,
    pick: impl Fn(&mut Inspector, &str, &mut Window, &mut Context<Inspector>) + Copy + 'static,
    cx: &mut Context<Inspector>,
) -> Div {
    // Resolve the choices on open, not on every frame or keystroke.
    let inspector = cx.weak_entity();
    let trigger = Button::new(format!("choose-{id}"))
        .accessibility_label(format!("Choose {label}"))
        .icon(IconName::ChevronDown)
        .small()
        .dropdown_menu(move |mut menu, _, cx| {
            let Some(view) = inspector.upgrade() else {
                return menu;
            };
            let choices = options(view.read(cx), cx);
            if choices.is_empty() {
                return menu.label("No loaded options. Type a value.");
            }
            menu = menu.scrollable(true).max_h(px(400.));
            for value in choices {
                let owner = inspector.clone();
                menu = menu.item(PopupMenuItem::new(value.clone()).on_click(
                    move |_, window, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            if options(this, cx).contains(&value) {
                                pick(this, &value, window, cx);
                                cx.notify();
                            }
                        });
                    },
                ));
            }
            menu
        });
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(4.))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .child(Input::new(input).id(id).aria_label(label).text_xs().h_7()),
        )
        .child(trigger)
}

pub(in crate::inspector) fn group(row: &ResourceSummary) -> &str {
    row.group
        .as_deref()
        .or_else(|| {
            row.api_version
                .as_deref()?
                .split_once('/')
                .map(|(group, _)| group)
        })
        .unwrap_or_default()
}

impl Inspector {
    pub(in crate::inspector) fn target_rows<'a>(
        &'a self,
        context: &'a str,
    ) -> impl Iterator<Item = &'a ResourceSummary> {
        self.observation
            .rows()
            .iter()
            .chain(self.workspace_read.iter().flat_map(|read| &read.rows))
            .filter(move |row| row.cluster == context)
    }

    pub(in crate::inspector) fn target_namespaces(&self, context: &str) -> BTreeSet<String> {
        self.observation
            .namespaces_for(context)
            .iter()
            .map(|ns| ns.name.clone())
            .chain(
                self.target_rows(context)
                    .filter_map(|row| row.namespace.clone()),
            )
            .collect()
    }
}
