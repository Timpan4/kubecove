//! A finite read pinned to the primary context and the scope chosen on Namespaces.
mod target;
use super::super::controls::{Variant, button};
use super::*;
use gpui_kit::{
    AppContext, Entity, Subscription,
    component::input::{Input, InputEvent, InputState},
};
use kubecove_lib::models::{AppErrorKind, WorkspaceEvent, WorkspaceEvents};

pub(super) struct EventView {
    pub(super) context: String,
    namespace: Option<String>,
    fetch: Fetch<WorkspaceEvents, AppError>,
    selected: Option<usize>,
    target: Fetch<(), &'static str>,
    severity: &'static str,
    reason: Entity<InputState>,
    text: Entity<InputState>,
    _subscriptions: [Subscription; 2],
}

impl Inspector {
    fn event_button(
        &self,
        label: String,
        caption: &'static str,
        selected: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let id = format!("workspace-events:{label}");
        self.event_control(id, label, caption, selected, cx, action)
    }

    fn event_control(
        &self,
        id: String,
        label: String,
        caption: &'static str,
        selected: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let focus = self.namespace_list.focus_handle(&id, cx);
        let action = std::rc::Rc::new(action);
        let click = action.clone();
        button(
            if selected {
                Variant::Default
            } else {
                Variant::Outline
            },
            24.,
            false,
        )
        .id(SharedString::from(id))
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(label)
        .track_focus(&focus)
        .focus_visible(|style| style.border_color(Tokens::ring()))
        .child(caption)
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| click(this, window, cx)))
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                cx.stop_propagation();
                action(this, window, cx);
            }
        }))
        .into_any_element()
    }

    pub(super) fn events_launcher(
        &self,
        namespace: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let context = self.scope.context.clone();
        let (label, caption) = match &namespace {
            Some(ns) => (format!("Events in {ns}"), "Events"),
            None => ("Cluster Events".to_owned(), "Cluster Events"),
        };
        self.event_button(label, caption, false, cx, move |this, window, cx| {
            if context.is_empty()
                || context != this.scope.context
                || namespace.as_deref().is_some_and(|ns| ns.trim().is_empty())
            {
                return;
            }
            let reason = cx.new(|cx| InputState::new(window, cx).placeholder("Filter by reason"));
            let text = cx.new(|cx| InputState::new(window, cx).placeholder("Search events"));
            let subscriptions = [&reason, &text].map(|input| {
                cx.subscribe_in(input, window, |_, _, event, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                })
            });
            this.namespace_list.events = Some(EventView {
                context: context.clone(),
                namespace: namespace.clone(),
                fetch: Fetch::Idle,
                selected: None,
                target: Fetch::Idle,
                severity: "All",
                reason,
                text,
                _subscriptions: subscriptions,
            });
            this.refresh_workspace_events(cx);
        })
    }

    fn refresh_workspace_events(&mut self, cx: &mut Context<Self>) {
        let Some(view) = &mut self.namespace_list.events else {
            return;
        };
        if view.context != self.scope.context {
            return;
        }
        view.target = Fetch::Idle;
        view.selected = None;
        let context = view.context.clone();
        let namespace = view.namespace.clone();
        let read = self
            .backend
            .workspace_events(context.clone(), namespace.clone());
        let read = self.timings.measure("list_workspace_events", read);
        view.fetch = Fetch::start(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(view) = &mut this.namespace_list.events
                    && this.page == Page::Namespaces
                    && this.scope.context == context
                    && view.context == context
                    && view.namespace == namespace
                {
                    view.fetch = match result {
                        Ok(data) => Fetch::Ready(data),
                        Err(error) => Fetch::Failed(error),
                    };
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn workspace_events_page(
        &self,
        view: &EventView,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = view.namespace.as_ref().map_or_else(
            || "Cluster Events".to_owned(),
            |ns| format!("Events in {ns}"),
        );
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(self.event_button(
                "Back to namespaces".into(),
                "Back to namespaces",
                false,
                cx,
                |this, _, cx| {
                    this.namespace_list.events = None;
                    cx.notify();
                },
            ))
            .child(
                div()
                    .id("workspace-events-title")
                    .test_support()
                    .aria_label(title.clone())
                    .child(ui::semibold(ui::sm(title))),
            )
            .child(ui::muted(ui::xs(view.context.clone())))
            .child(div().flex_1())
            .child(self.event_button(
                "Refresh events".into(),
                "Refresh events",
                false,
                cx,
                |this, _, cx| this.refresh_workspace_events(cx),
            ));
        let mut filters = div().flex().flex_wrap().items_center().gap(px(6.));
        for severity in ["All", "Normal", "Warning"] {
            filters = filters.child(self.event_button(
                severity.into(),
                severity,
                view.severity == severity,
                cx,
                move |this, _, cx| {
                    if let Some(view) = &mut this.namespace_list.events {
                        view.severity = severity;
                        cx.notify();
                    }
                },
            ));
        }
        for (input, label) in [
            (&view.reason, "Filter by reason"),
            (&view.text, "Search events"),
        ] {
            filters = filters.child(
                div().flex_1().min_w(px(160.)).child(
                    Input::new(input)
                        .id(label)
                        .aria_label(label)
                        .text_size(px(12.))
                        .h(px(28.)),
                ),
            );
        }
        let body = match &view.fetch {
            Fetch::Idle | Fetch::Loading { .. } => div()
                .flex()
                .gap(px(8.))
                .child(ui::spinner(16., Tokens::muted_foreground()))
                .child(ui::sm("Loading events"))
                .into_any_element(),
            Fetch::Failed(error) => self.page_read_failure(
                if error.kind == AppErrorKind::Forbidden {
                    "Access denied to events"
                } else {
                    "Failed to load events"
                },
                error,
                Operation::Resources,
                cx,
            ),
            Fetch::Ready(data) => view.rows(self, data, cx),
        };
        div()
            .flex()
            .flex_col()
            .w_full()
            .max_w(px(1024.))
            .mx_auto()
            .p(px(16.))
            .gap(px(12.))
            .child(header)
            .child(filters)
            .child(body)
            .into_any_element()
    }
}

impl EventView {
    fn rows(
        &self,
        inspector: &Inspector,
        data: &WorkspaceEvents,
        cx: &mut Context<Inspector>,
    ) -> AnyElement {
        let reason = self.reason.read(cx).value().trim().to_lowercase();
        let text = self.text.read(cx).value().trim().to_lowercase();
        let mut rows = div().flex().flex_col().when(data.partial, |rows| {
            rows.child(ui::sm("Partial results · Some events may be missing."))
        });
        let mut found = false;
        for (index, item) in data.items.iter().enumerate() {
            let event = &item.event;
            if (self.severity != "All" && self.severity != event.event_type)
                || (!reason.is_empty() && !event.reason.to_lowercase().contains(&reason))
            {
                continue;
            }
            let target = target_label(item);
            let seen = event.last_seen_at.as_deref().unwrap_or(&event.last_seen);
            let details = format!("{} · Count {} · Source {}", seen, event.count, event.source);
            let heading = format!("{} · {}", event.event_type, event.reason);
            let fields = [heading.as_str(), &target, &event.message, &details];
            let searchable = [
                event.message.as_str(),
                &event.reason,
                &event.source,
                event.namespace.as_deref().unwrap_or_default(),
                &item.cluster,
                item.api_version.as_deref().unwrap_or_default(),
                item.kind.as_deref().unwrap_or_default(),
                item.namespace.as_deref().unwrap_or_default(),
                item.name.as_deref().unwrap_or_default(),
                item.uid.as_deref().unwrap_or_default(),
            ];
            if !text.is_empty()
                && !searchable
                    .iter()
                    .any(|field| field.to_lowercase().contains(&text))
            {
                continue;
            }
            found = true;
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("workspace-event:{index}")))
                    .test_support()
                    .aria_label(fields.join(" · "))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .py(px(10.))
                    .border_b_1()
                    .border_color(Tokens::border())
                    .child(ui::semibold(ui::sm(heading)))
                    .child(ui::xs(target))
                    .child(ui::sm(event.message.clone()))
                    .child(ui::muted(ui::xs(details)))
                    .child(inspector.target_button(item, index, cx)),
            );
        }
        rows.when(!found, |rows| {
            rows.child(if data.items.is_empty() {
                empty_state("No events found", "Refresh events to check again.")
            } else {
                empty_state("No matching events", "Try All or clear the filters.")
            })
        })
        .into_any_element()
    }
}

fn target_label(item: &WorkspaceEvent) -> String {
    let field = |value: &Option<String>| {
        value
            .as_deref()
            .filter(|v| !v.is_empty())
            .unwrap_or("unknown")
            .to_owned()
    };
    format!(
        "{} · {} · {}/{} · Namespace {} · UID {}",
        item.cluster,
        field(&item.api_version),
        field(&item.kind),
        field(&item.name),
        field(&item.namespace),
        field(&item.uid)
    )
}
