//! The visible side of the typed search filters: the active filters with their
//! errors, and preset choices for restarts and age. Mirrors
//! `ResourceQueryStatus.svelte` and `ResourceQueryControls.svelte`.

use super::Inspector;
use super::controls::{Variant, button};
use crate::resource_query::{Field, Term, remove_term, replace_term};
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Palette, Tokens};
use crate::ui;
use gpui_kit::{
    AnyElement, ClickEvent, Context, FocusHandle, Focusable, Role, SharedString, Window, div,
    prelude::*, px,
};

type Preset = (&'static str, Option<&'static str>);
const PRESETS: [(Field, &str, [Preset; 4]); 2] = [
    (
        Field::Restarts,
        "Restarts",
        [
            ("Any", None),
            ("1 or more", Some("restarts>=1")),
            ("3 or more", Some("restarts>=3")),
            ("10 or more", Some("restarts>=10")),
        ],
    ),
    (
        Field::Age,
        "Age",
        [
            ("Any", None),
            ("Under 1h", Some("age<1h")),
            ("Under 24h", Some("age<24h")),
            ("Over 7d", Some("age>7d")),
        ],
    ),
];

impl Inspector {
    /// Rewrites the search text, which filters the rows as typing it does.
    fn edit_search(
        &mut self,
        edit: impl FnOnce(&str) -> String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = edit(&self.search.read(cx).value());
        self.search
            .update(cx, |input, cx| input.set_value(next, window, cx));
        self.table_page = 0;
        self.filter_search(cx);
    }

    /// Removes the filter at `position`. The next filter takes the removed one's
    /// button and its focus. After the last one, focus goes to the filter before
    /// it, or to the search box.
    fn remove_query_term(&mut self, position: usize, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.query_term_focus(position, cx).is_focused(window);
        self.edit_search(|search| remove_term(search, position), window, cx);
        let left = self.filters.query.terms.len();
        if !focused || position < left {
            return;
        }
        match left.checked_sub(1) {
            Some(last) => self.query_term_focus(last, cx),
            None => self.search.read(cx).focus_handle(cx),
        }
        .focus(window, cx);
    }

    fn query_term_focus(&self, position: usize, cx: &mut Context<Self>) -> FocusHandle {
        self.table_tab_stop(&format!("grouping:resource-query-term:{position}"), cx)
    }

    /// The error of the typed filters, or each filter with a button that removes it.
    pub(super) fn query_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let query = &self.filters.query;
        if let Some(error) = &query.error {
            let message = format!("{error} No resources are shown until the filter is fixed.");
            return Some(
                ui::xs(message.clone())
                    .mt(px(8.))
                    .text_color(Tokens::destructive())
                    .id("resource-query-error")
                    .test_support()
                    .role(Role::Alert)
                    .aria_label(message)
                    .into_any_element(),
            );
        }
        if query.terms.is_empty() {
            return None;
        }
        let contexts = self.workspace_contexts();
        let kinds = self.shown_kind_labels();
        let hints = query.unread_hints(&kinds, &self.selected_namespaces(), &contexts);
        let terms = query.terms.iter().enumerate().map(|(position, term)| {
            let text = term.text();
            let id = format!("resource-query-term:{position}");
            let focus = self.query_term_focus(position, cx);
            button(Variant::Outline, 20., false)
                .id(SharedString::from(id))
                .test_support()
                .role(Role::Button)
                .aria_label(format!("Remove filter {text}"))
                .track_focus(&focus)
                .focus_visible(|style| style.border_color(Tokens::ring()))
                .max_w(px(256.))
                .child(div().min_w_0().truncate().font_family(MONO).child(text))
                .child(ui::icon("x", 12., Tokens::foreground()))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.remove_query_term(position, window, cx);
                }))
        });
        Some(
            div()
                .mt(px(8.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .id("resource-query-filters")
                        .test_support()
                        .role(Role::Group)
                        .aria_label("Local filters")
                        .aria_description("These filter the rows that were already read. They do not change what is read from the cluster.")
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.))
                        .child(ui::muted(ui::xs("Local filters")))
                        .children(terms.collect::<Vec<_>>()),
                )
                .children(hints.into_iter().enumerate().map(|(index, hint)| {
                    ui::xs(hint.clone())
                        .text_color(Palette::amber300())
                        .id(("resource-query-hint", index))
                        .test_support()
                        .role(Role::Status)
                        .aria_label(hint)
                }))
                .into_any_element(),
        )
    }

    /// Preset filters that write the same terms a user can type.
    pub(super) fn query_presets(&self, cx: &mut Context<Self>) -> AnyElement {
        let groups = PRESETS.map(|(field, title, options)| {
            let typed: Vec<_> = self
                .filters
                .query
                .terms
                .iter()
                .filter(|term| term.field == field)
                .map(Term::text)
                .collect();
            let buttons = options.map(|(label, term)| {
                // With a mistake in the search no filter is parsed, so no choice is known to be active.
                let active = self.filters.query.error.is_none()
                    && match term {
                        None => typed.is_empty(),
                        Some(term) => typed.len() == 1 && typed[0] == term,
                    };
                let name = format!("{title}: {label}");
                let focus = self.table_tab_stop(&format!("grouping:{name}"), cx);
                button(
                    if active {
                        Variant::Secondary
                    } else {
                        Variant::Ghost
                    },
                    crate::design::tokens::PRESET,
                    false,
                )
                .id(SharedString::from(format!("resource-query-preset:{name}")))
                .test_support()
                .role(Role::Button)
                .aria_label(name)
                .aria_description(if active { "pressed" } else { "unpressed" })
                .track_focus(&focus)
                .focus_visible(|style| style.border_color(Tokens::ring()))
                .child(label)
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.edit_search(|search| replace_term(search, field, term), window, cx);
                }))
            });
            div()
                .id(SharedString::from(format!("resource-query-group:{title}")))
                .test_support()
                .role(Role::Group)
                .aria_label(format!("{title} filter"))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.))
                .child(ui::semibold(ui::text(
                    title,
                    crate::design::tokens::LABEL,
                    16.,
                )))
                .children(buttons)
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(16.))
            .gap_y(px(4.))
            .mt(px(6.))
            .children(groups)
            .child(ui::muted(ui::text(
                "Restarts and Age filter rows that were already read. You can also type filters in the search box, such as kind=Pod restarts>=3 age<2h.",
                11.,
                16.,
            )))
            .into_any_element()
    }
}
