//! The Pod and container picker of an aggregate stream, `LogSources.svelte`.
use super::super::Inspector;
use super::super::controls::{Variant, button};
use super::super::launcher_form::check_row;
use super::super::logs_state::LogsState;
use super::super::overlay_motion::{Overlay, OverlayMotion, Tooltip};
use super::super::settings_page::switch;
use crate::focus_reveal::RevealFocusExt as _;
use crate::log_sources::{
    LogPod, SourceReport, set_follow, status_label, toggle_container, toggle_pod,
};
use crate::targets::{ObservedElement, TestSupportExt};
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{
    AnyElement, ClickEvent, Context, Div, FontWeight, MouseDownEvent, SharedString, Stateful,
    deferred, div, prelude::*, px, relative,
};
use kubecove_lib::models::LogPodSelection;

pub(super) fn sources_picker(
    logs: &LogsState,
    panel: bool,
    motion: &OverlayMotion,
    cx: &mut Context<Inspector>,
) -> Option<AnyElement> {
    let id = logs.id;
    // A Pod stream reports only its clock.
    let report = logs
        .sources
        .report
        .as_ref()
        .filter(|_| logs.is_aggregate())?;
    let (selected, total) = report.pod_counts(&logs.sources.selection);
    let title = format!("{selected} of {total} Pods selected");
    let text = if selected == total {
        format!("Pods · {total}")
    } else {
        format!("Pods · {selected} of {total}")
    };
    let trigger = button(Variant::Outline, 28., false)
        .id("log-sources")
        .test_support()
        .aria_label(format!("Log Pods and containers, {title}"))
        .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
        .pr(px(6.))
        .font_weight(FontWeight::NORMAL)
        .child(
            div()
                .id("log-sources-count")
                .test_support()
                .aria_label(text.clone())
                .child(text),
        )
        .child(ui::icon("chevron-down", 14., Tokens::foreground()))
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            if let Some(logs) = this.logs_state(id) {
                let closed_by = logs.sources.menu_closed_by.take();
                let same_press = matches!(event, ClickEvent::Mouse(click) if closed_by == Some(click.down.position));
                logs.sources.menu_open = !logs.sources.menu_open && !same_press;
            }
            cx.notify();
        }));
    let overlay = if panel {
        Overlay::LogSources
    } else {
        Overlay::DockLogSources
    };
    let menu = motion.sample(overlay, logs.sources.menu_open).map(|shown| {
        deferred(shown.surface(sources_menu(logs, report, panel, cx))).with_priority(1)
    });
    Some(
        div()
            .relative()
            .flex_none()
            .child(trigger)
            .children(menu)
            .into_any_element(),
    )
}

fn sources_menu(
    logs: &LogsState,
    report: &SourceReport,
    panel: bool,
    cx: &mut Context<Inspector>,
) -> ObservedElement<Stateful<Div>> {
    let id = logs.id;
    let selection = &logs.sources.selection;
    let follow = matches!(selection.pods, LogPodSelection::Follow { .. });
    // A Service owns no Pods, so its selector alone decides who joins.
    let follow_text = match (follow, logs.resource.kind == "Service") {
        (false, _) => "Only the selected Pods are read.",
        (true, true) => "Pods that match the Service selector are read too.",
        (true, false) => "Pods that join are read too.",
    };
    let next = set_follow(selection, report, !follow);
    let containers = report.containers();
    let pods = report.pods(selection);
    let (read, total) = report.progress();
    let coverage = format!("{read} of {total} containers read");
    div()
        .id("log-sources-menu")
        .test_support()
        .occlude()
        .absolute()
        // The dock sits at the window's bottom, so its menu opens upward.
        .when(panel, |menu| menu.top(relative(1.)).mt(px(4.)))
        .when(!panel, |menu| menu.bottom(relative(1.)).mb(px(4.)))
        .right_0()
        .w(px(320.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .p(px(12.))
        .rounded(px(10.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::card())
        .shadow_md()
        .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            if let Some(logs) = this.logs_state(id).filter(|logs| logs.sources.menu_open) {
                logs.sources.menu_open = false;
                logs.sources.menu_closed_by = Some(event.position);
            }
            cx.notify();
        }))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .min_w_0()
                        .child(ui::medium(ui::xs("Follow new Pods")))
                        .child(ui::muted(ui::xs(follow_text))),
                )
                .child(switch("Follow new Pods", follow).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.select_log_sources(id, next.clone(), window, cx);
                    },
                ))),
        )
        .when(containers.len() > 1, |menu| {
            menu.child(
                div()
                    .flex()
                    .flex_col()
                    .child(ui::muted(ui::xs("Containers")))
                    .children(containers.iter().map(|name| {
                        let next = toggle_container(selection, name);
                        check_row(
                            format!("log-include-container:{name}").into(),
                            name,
                            !selection.excluded_containers.contains(name),
                            false,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.select_log_sources(id, next.clone(), window, cx);
                            },
                        ))
                    })),
            )
        })
        .child(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_between()
                        .gap_x(px(12.))
                        .child(ui::muted(ui::xs("Pods")))
                        .child(
                            ui::muted(ui::xs(coverage.clone()))
                                .id("log-sources-coverage")
                                .test_support()
                                .aria_label(coverage),
                        ),
                )
                .child(
                    div()
                        .id("log-sources-pods")
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .max_h(px(256.))
                        .overflow_y_scroll()
                        .children(pods.iter().map(|pod| pod_row(logs, pod, cx)))
                        .when(pods.is_empty(), |list| {
                            list.child(ui::muted(ui::xs("No matching Pods")))
                        })
                        .reveal_focus(),
                ),
        )
}

fn pod_row(logs: &LogsState, pod: &LogPod<'_>, cx: &mut Context<Inspector>) -> Div {
    let id = logs.id;
    let disabled = pod.left || pod.uid.is_empty();
    let title = if pod.uid.is_empty() {
        pod.name.to_owned()
    } else {
        format!("{} · UID {}", pod.name, pod.uid)
    };
    let row = check_row(
        format!("log-include-pod:{}", pod.label).into(),
        &pod.label,
        pod.included && !pod.left,
        disabled,
    )
    .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx));
    let row = if disabled {
        row
    } else {
        let next = toggle_pod(&logs.sources.selection, pod.uid);
        row.on_click(cx.listener(move |this, _, window, cx| {
            this.select_log_sources(id, next.clone(), window, cx);
        }))
    };
    div()
        .flex()
        .flex_none()
        .flex_col()
        .child(row)
        .children(pod.sources.iter().map(|state| {
            let text = format!("{}: {}", state.container, status_label(state.status));
            let label = format!("{}/{text}", pod.label);
            div()
                .pl(px(32.))
                .child(
                    ui::muted(ui::xs(text))
                        .id(SharedString::from(format!(
                            "log-source-state:{}/{}",
                            pod.uid, state.container
                        )))
                        .test_support()
                        .aria_label(label),
                )
                .children(
                    state
                        .message
                        .as_ref()
                        .map(|message| ui::muted(ui::xs(message.clone())).opacity(0.8)),
                )
        }))
}
