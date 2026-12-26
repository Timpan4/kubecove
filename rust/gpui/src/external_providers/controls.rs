//! What the provider panel, the metric history and the cost view share.

use crate::control_motion;
use crate::inspector::Inspector;
use crate::inspector::controls::{Variant, button, segment, segment_pill};
use crate::inspector::delivery_trace::zoned_timestamp;
use crate::preferences::TimestampTimezone;
use crate::targets::{ObservedElement, TestSupportExt};
use crate::theme::Tokens;
use crate::ui::{self, Tone};
use gpui_kit::accesskit::Toggled;
use gpui_kit::{
    AnyElement, Context, Div, Role, SharedString, Stateful, Window, div, prelude::*, px,
};
use kubecove_lib::models::{
    AppError, ExternalProviderList, ExternalProviderProfile, MetricCoverage,
    redact_sensitive_detail,
};

/// A segmented choice with the semantics of a radio group. The IDs are `id` and `id:label`.
pub(in crate::inspector) fn radio_group<T: Clone + PartialEq + 'static>(
    id: &str,
    label: &'static str,
    options: Vec<(T, SharedString)>,
    active: &T,
    choose: impl Fn(&mut Inspector, T, &mut Window, &mut Context<Inspector>) + Clone + 'static,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let slide = control_motion::Slide::new();
    let position = options
        .iter()
        .position(|(option, _)| option == active)
        .unwrap_or_default();
    let pill = segment_pill(
        &slide,
        SharedString::from(format!("segment-pill:{id}")),
        position,
    );
    let segments: Vec<_> = options
        .into_iter()
        .map(|(option, name)| {
            let selected = option == *active;
            let choose = choose.clone();
            let item = div()
                .id(SharedString::from(format!("{id}:{name}")))
                .test_support()
                .role(Role::RadioButton)
                .aria_label(name.clone())
                .aria_toggled(toggled(selected))
                .cursor_pointer()
                .flex()
                .items_center()
                .h(px(24.))
                .px(px(8.))
                .rounded(px(8.))
                .child(ui::medium(ui::xs(name.clone())))
                .on_click(cx.listener(move |this, _, window, cx| {
                    choose(this, option.clone(), window, cx);
                }));
            let item = control_motion::eased(
                SharedString::from(format!("segment:{id}:{name}")),
                selected,
                move |on| segment(item, on),
            );
            slide.option(selected, item)
        })
        .collect();
    let group = div()
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .p(px(2.))
        .rounded(px(10.))
        .bg(Tokens::background())
        .border_1()
        .border_color(Tokens::border().opacity(0.6))
        .id(SharedString::from(id.to_owned()))
        .test_support()
        .role(Role::RadioGroup)
        .aria_label(label)
        .child(pill)
        .children(segments);
    // The group keeps its width beside other controls.
    div().flex().child(group).into_any_element()
}

/// The card of a section that opens on request, with the ID of `area::section`.
pub(in crate::inspector) fn region(title: &'static str, children: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(12.))
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::background().opacity(0.7))
        .id(SharedString::from(format!("area-section:{title}")))
        .test_support()
        .role(Role::Region)
        .aria_label(title)
        .children(children)
        .into_any_element()
}

/// The section's heading, which opens and closes it.
pub(in crate::inspector) fn disclosure(
    id: String,
    title: &'static str,
    open: bool,
    toggle: impl Fn(&mut Inspector, &mut Context<Inspector>) + 'static,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .w_full()
        .rounded(px(4.))
        .id(SharedString::from(id))
        .test_support()
        .role(Role::Button)
        .aria_label(title)
        .aria_expanded(open)
        .cursor_pointer()
        .child(ui::chevron(
            14.,
            Tokens::muted_foreground(),
            if open { 1. } else { 0. },
        ))
        .child(ui::caps(title, 12.))
        .on_click(cx.listener(move |this, _, _, cx| toggle(this, cx)))
        .into_any_element()
}

/// What stands at the end of a section's controls: "Refresh" with something to read, and the
/// "Metrics providers" dialog for `context`.
pub(in crate::inspector) fn section_actions(
    id: &str,
    context: String,
    refreshing: Option<bool>,
    refresh: impl Fn(&mut Inspector, &mut Context<Inspector>) + 'static,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    div()
        .flex()
        .gap(px(8.))
        .ml_auto()
        .children(refreshing.map(|refreshing| {
            small_button(
                format!("{id}-refresh"),
                "Refresh",
                refreshing,
                move |this, _, cx| refresh(this, cx),
                cx,
            )
        }))
        .child(small_button(
            format!("{id}-manage"),
            "Manage providers",
            false,
            move |this, window, cx| this.open_external_providers(context.clone(), window, cx),
            cx,
        ))
        .into_any_element()
}

/// A radio group for names that can be long or many, so its options wrap. `Choice.svelte`.
/// The IDs are `id` and `id:name`.
pub(in crate::inspector) fn choice(
    id: &str,
    label: &'static str,
    options: Vec<(String, String)>,
    active: &str,
    choose: impl Fn(&mut Inspector, String, &mut Window, &mut Context<Inspector>) + Clone + 'static,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let options: Vec<_> = options
        .into_iter()
        .map(|(value, name)| {
            let selected = value == active;
            let choose = choose.clone();
            let variant = if selected {
                Variant::Secondary
            } else {
                Variant::Outline
            };
            button(variant, 24., false)
                .max_w_full()
                .child(div().min_w_0().truncate().child(name.clone()))
                .id(SharedString::from(format!("{id}:{value}")))
                .test_support()
                .role(Role::RadioButton)
                .aria_label(name)
                .aria_toggled(toggled(selected))
                .on_click(cx.listener(move |this, _, window, cx| {
                    choose(this, value.clone(), window, cx);
                }))
        })
        .collect();
    div()
        .flex()
        .flex_wrap()
        .min_w_0()
        .gap(px(6.))
        .id(SharedString::from(id.to_owned()))
        .test_support()
        .role(Role::RadioGroup)
        .aria_label(label)
        .children(options)
        .into_any_element()
}

/// Which provider answers, when several of a kind are registered.
pub(in crate::inspector) fn provider_choice(
    id: &str,
    list: &ExternalProviderList,
    shown: &ExternalProviderProfile,
    choose: impl Fn(&mut Inspector, String, &mut Window, &mut Context<Inspector>) + Clone + 'static,
    cx: &mut Context<Inspector>,
) -> Option<AnyElement> {
    let options: Vec<_> = list
        .providers
        .iter()
        .filter(|provider| provider.kind == shown.kind)
        .map(|provider| (provider.id.clone(), provider.name.clone()))
        .collect();
    (options.len() > 1).then(|| choice(id, "Provider", options, &shown.id, choose, cx))
}

fn toggled(on: bool) -> Toggled {
    if on { Toggled::True } else { Toggled::False }
}

fn line(text: Div, id: String, label: SharedString) -> ObservedElement<Stateful<Div>> {
    text.min_w_0()
        .id(SharedString::from(id))
        .test_support()
        .aria_label(label)
}

/// One line of explanation.
pub(in crate::inspector) fn note(
    id: impl Into<String>,
    text: impl Into<SharedString>,
) -> AnyElement {
    let text = text.into();
    line(ui::muted(ui::xs(text.clone())), id.into(), text).into_any_element()
}

/// Why a form or a write failed.
pub(in crate::inspector) fn alert(
    id: impl Into<String>,
    text: impl Into<SharedString>,
) -> AnyElement {
    let text = text.into();
    let failure = ui::xs(text.clone()).text_color(Tokens::destructive());
    line(failure, id.into(), text)
        .role(Role::Alert)
        .into_any_element()
}

/// A failed read with its message and a retry. The IDs are `id` and `id-retry`.
/// `ReadError.svelte`.
pub(in crate::inspector) fn read_error(
    id: &str,
    title: &'static str,
    error: &AppError,
    retrying: bool,
    retry: impl Fn(&mut Inspector, &mut Context<Inspector>) + 'static,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let message = redact_sensitive_detail(&error.message);
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(8.))
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::destructive().opacity(0.4))
        .id(SharedString::from(id.to_owned()))
        .test_support()
        .role(Role::Alert)
        .aria_label(title)
        .aria_description(message.clone())
        .child(ui::semibold(ui::xs(title)))
        .child(ui::muted(ui::xs(message)))
        .child(small_button(
            format!("{id}-retry"),
            "Try again",
            retrying,
            move |this, _, cx| retry(this, cx),
            cx,
        ))
        .into_any_element()
}

/// An outline button that does nothing while `disabled`.
pub(in crate::inspector) fn small_button(
    id: String,
    label: &'static str,
    disabled: bool,
    act: impl Fn(&mut Inspector, &mut Window, &mut Context<Inspector>) + 'static,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    button(Variant::Outline, 24., disabled)
        .child(label)
        .id(SharedString::from(id))
        .test_support()
        .role(Role::Button)
        .aria_label(label)
        .on_click(cx.listener(move |this, _, window, cx| {
            if !disabled {
                act(this, window, cx);
            }
        }))
        .into_any_element()
}

pub(in crate::inspector) fn coverage_text(coverage: MetricCoverage) -> &'static str {
    match coverage {
        MetricCoverage::Complete => "Complete",
        MetricCoverage::Partial => "Partial",
        MetricCoverage::NoData => "No data",
        MetricCoverage::Denied => "Access denied",
        MetricCoverage::TimedOut => "Timed out",
        MetricCoverage::Failed => "Failed",
    }
}

pub(in crate::inspector) fn coverage_badge(id: String, coverage: MetricCoverage) -> AnyElement {
    let tone = match coverage {
        MetricCoverage::Complete | MetricCoverage::NoData => Tone::Neutral,
        MetricCoverage::Partial => Tone::Warning,
        MetricCoverage::Denied | MetricCoverage::TimedOut | MetricCoverage::Failed => Tone::Error,
    };
    let text = coverage_text(coverage);
    ui::status_badge(tone, text)
        .id(SharedString::from(id))
        .test_support()
        .aria_label(text)
        .into_any_element()
}

/// `seconds` since the Unix epoch in the user's timezone, with the zone's name.
pub(in crate::inspector) fn time_text(seconds: i64, timezone: TimestampTimezone) -> String {
    chrono::DateTime::from_timestamp(seconds, 0).map_or_else(
        || seconds.to_string(),
        |time| zoned_timestamp(&time.to_rfc3339(), timezone),
    )
}

/// At most `digits` (0, 2 or 3) decimals without trailing zeros. Use never reads as zero.
pub(in crate::inspector) fn number(value: f64, digits: usize) -> String {
    let smallest = match digits {
        0 => 1.,
        2 => 0.01,
        _ => 0.001,
    };
    if value > 0. && value < smallest {
        return format!("<{smallest}");
    }
    let mut text = format!("{value:.digits$}");
    if text.contains('.') {
        text.truncate(text.trim_end_matches('0').trim_end_matches('.').len());
    }
    text
}

/// The controls of a section in one row that wraps.
pub(in crate::inspector) fn controls(children: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .children(children)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn use_never_reads_as_zero() {
        assert_eq!(number(0., 2), "0");
        assert_eq!(number(0.25, 2), "0.25");
        assert_eq!(number(48., 2), "48");
        assert_eq!(number(100., 0), "100");
        assert_eq!(number(0.004, 2), "<0.01");
        assert_eq!(number(0.4, 0), "<1");
    }
}
