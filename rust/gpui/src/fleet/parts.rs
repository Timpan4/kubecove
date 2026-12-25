//! The pieces the regions of the Fleet page share.

use super::model::{Fact, NOT_READ};
use crate::inspector::surface::small_button;
use crate::targets::{ObservedElement, TestSupportExt};
use crate::theme::{Palette, Tokens};
use crate::ui;
use gpui_kit::{AnyElement, Div, Hsla, Role, SharedString, Stateful, div, prelude::*, px};

/// What a region's border and padding take from the page's width.
pub(super) const REGION_INSET: f32 = 26.;
const GAP: f32 = 12.;
/// Narrower cards would wrap most of their facts.
const CARD: f32 = 340.;

pub(super) fn stack(gap: f32) -> Div {
    div().flex().flex_col().min_w_0().gap(px(gap))
}

/// As many equal cards beside each other as fit in `width`.
pub(super) fn cards(width: f32, cards: Vec<AnyElement>) -> Div {
    let columns = ((width + GAP) / (CARD + GAP)).floor().max(1.);
    let card = ((width - GAP * (columns - 1.)) / columns).floor().max(0.);
    div()
        .flex()
        .flex_wrap()
        .gap(px(GAP))
        .children(cards.into_iter().map(|child| {
            div()
                .flex()
                .flex_col()
                .w(px(card))
                .max_w_full()
                .child(child)
        }))
}

/// One of the page's four regions. `heading` is its name, with a count where it has one.
pub(super) fn region(
    name: &'static str,
    heading: String,
    actions: Vec<AnyElement>,
    body: Div,
) -> AnyElement {
    stack(12.)
        .id(SharedString::from(format!("fleet-region:{name}")))
        .test_support()
        .role(Role::Region)
        .aria_label(name)
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::background().opacity(0.7))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .min_h(px(28.))
                .child(
                    ui::caps(&heading, 12.)
                        .id(SharedString::from(format!("fleet-heading:{name}")))
                        .test_support()
                        .role(Role::Heading)
                        .aria_label(heading),
                )
                .child(div().flex_1())
                .children(actions),
        )
        .child(body)
        .into_any_element()
}

/// A card for one context.
pub(super) fn card(id: String, label: String) -> ObservedElement<Stateful<Div>> {
    ui::panel()
        .id(SharedString::from(id))
        .test_support()
        .role(Role::Group)
        .aria_label(label)
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(px(8.))
        .p(px(12.))
}

/// A small button. The caller adds what it does.
pub(super) fn action(
    id: impl Into<SharedString>,
    icon: Option<&str>,
    label: impl Into<SharedString>,
) -> ObservedElement<Stateful<Div>> {
    let label = label.into();
    small_button(icon, label.clone())
        .id(id.into())
        .test_support()
        .role(Role::Button)
        .aria_label(label)
        .cursor_pointer()
}

pub(super) fn text(id: impl Into<SharedString>, text: String, color: Hsla) -> AnyElement {
    ui::xs(text.clone())
        .text_color(color)
        .min_w_0()
        .id(id.into())
        .test_support()
        .aria_label(text)
        .into_any_element()
}

pub(super) fn notes(id: &str, notes: Vec<String>) -> Vec<AnyElement> {
    notes
        .into_iter()
        .enumerate()
        .map(|(index, note)| text(format!("{id}:{index}"), note, Tokens::muted_foreground()))
        .collect()
}

/// A `dl`: one row for each fact, whose accessible name is `Label: value`.
pub(super) fn facts(id: &str, facts: Vec<Fact>) -> Div {
    stack(4.).children(facts.into_iter().map(|Fact { label, value }| {
        let color = if value.starts_with(NOT_READ) {
            Tokens::muted_foreground()
        } else {
            Tokens::foreground()
        };
        div()
            .id(SharedString::from(format!("{id}:{label}")))
            .test_support()
            .aria_label(format!("{label}: {value}"))
            .flex()
            .gap(px(8.))
            .child(ui::muted(ui::xs(label)).flex_none().w(px(112.)))
            .child(ui::xs(value).text_color(color).flex_1().min_w_0())
    }))
}

/// A list with its name above it.
pub(super) fn list(id: String, name: String, items: Vec<AnyElement>) -> AnyElement {
    stack(4.)
        .id(SharedString::from(id))
        .test_support()
        .role(Role::List)
        .aria_label(name.clone())
        .child(ui::medium(ui::xs(name)))
        .children(items)
        .into_any_element()
}

/// A line of a list.
pub(super) fn item(id: String, text: String) -> ObservedElement<Stateful<Div>> {
    div()
        .id(SharedString::from(id))
        .test_support()
        .role(Role::ListItem)
        .aria_label(text)
        .min_w_0()
}

/// The reads one context could not answer, or nothing.
pub(super) fn gaps<'a>(id: &str, messages: impl Iterator<Item = &'a str>) -> Option<AnyElement> {
    let items: Vec<_> = messages
        .enumerate()
        .map(|(index, message)| {
            item(format!("{id}:{index}"), message.to_owned())
                .child(ui::xs(message.to_owned()).text_color(Palette::amber300()))
                .into_any_element()
        })
        .collect();
    (!items.is_empty()).then(|| list(id.to_owned(), "Unavailable reads".into(), items))
}

/// The card of a context that has no report: that it is being read, or why it has none.
pub(super) fn no_report(id: String, context: &str, failure: Option<&str>) -> AnyElement {
    match failure {
        Some(message) => text(id, message.to_owned(), Tokens::destructive()),
        None => text(id, format!("Reading {context}"), Tokens::muted_foreground()),
    }
}
