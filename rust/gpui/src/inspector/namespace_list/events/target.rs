use super::*;
use kubecove_lib::commands::builtin_kinds::builtin_kind;
use kubecove_lib::models::ResourceSummary;

const MISSING: &str = "The original object is unavailable or has been replaced.";

fn supported(item: &WorkspaceEvent, context: &str) -> bool {
    let Some(kind) = item.kind.as_deref().and_then(builtin_kind) else {
        return false;
    };
    let Some(version) = item.api_version.as_deref() else {
        return false;
    };
    let (group, version) = version.split_once('/').unwrap_or(("", version));
    kind.table
        && kind.group == group
        && kind.version == version
        && !context.is_empty()
        && item.cluster == context
        && item.name.as_deref().is_some_and(|s| !s.trim().is_empty())
        && item.uid.as_deref().is_some_and(|s| !s.trim().is_empty())
        && match item.namespace.as_deref() {
            Some(ns) => kind.namespaced && !ns.trim().is_empty(),
            None => !kind.namespaced,
        }
}

fn matches(item: &WorkspaceEvent, row: &ResourceSummary) -> bool {
    item.cluster == row.cluster
        && item.api_version == row.api_version
        && item.kind.as_deref() == Some(&row.kind)
        && item.namespace == row.namespace
        && item.name.as_deref() == Some(&row.name)
        && item.uid == row.uid
}

impl Inspector {
    pub(super) fn target_button(
        &self,
        item: &WorkspaceEvent,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !supported(item, &self.scope.context) {
            return ui::muted(ui::xs("Target identity incomplete or unsupported."))
                .into_any_element();
        }
        let label = format!(
            "Inspect {}/{} for {}",
            item.kind.as_deref().unwrap_or_default(),
            item.name.as_deref().unwrap_or_default(),
            item.event.reason
        );
        let item = item.clone();
        let mut row = div()
            .flex()
            .gap(px(8.))
            .items_center()
            .child(self.event_control(
                format!("workspace-event-open:{index}"),
                label,
                "Inspect object",
                false,
                cx,
                move |this, window, cx| {
                    let item = item.clone();
                    this.navigate_or_defer(window, cx, move |this, window, cx| {
                        this.inspect_event_target(item, index, window, cx)
                    });
                },
            ));
        if let Some(view) = &self.namespace_list.events
            && view.selected == Some(index)
        {
            let message = match &view.target {
                Fetch::Failed(message) => Some(*message),
                Fetch::Loading { .. } => Some("Checking identity…"),
                _ => None,
            };
            if let Some(message) = message {
                row = row.child(
                    div()
                        .id("workspace-event-result")
                        .test_support()
                        .aria_label(message)
                        .child(ui::xs(message)),
                );
            }
        }
        row.into_any_element()
    }

    fn inspect_event_target(
        &mut self,
        item: WorkspaceEvent,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = &mut self.namespace_list.events else {
            return;
        };
        if self.page != Page::Namespaces
            || !supported(&item, &self.scope.context)
            || !view
                .fetch
                .ready()
                .and_then(|data| data.items.get(index))
                .is_some_and(|current| current.uid == item.uid && current.cluster == item.cluster)
        {
            return;
        }
        let (Some(kind), Some(name)) = (&item.kind, &item.name) else {
            return;
        };
        let read = self.backend.event_target(
            item.cluster.clone(),
            kind.clone(),
            name.clone(),
            item.namespace.clone(),
        );
        let read = self.timings.measure("get_resource_details", read);
        view.selected = Some(index);
        view.target = Fetch::start(cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(view) = &mut this.namespace_list.events else {
                    return;
                };
                if this.page != Page::Namespaces
                    || this.scope.context != item.cluster
                    || view.selected != Some(index)
                {
                    return;
                }
                view.target = Fetch::Idle;
                match result {
                    Ok(data) if matches(&item, &data.summary) => {
                        // The open detail may have gained a draft or exec session during the read.
                        this.navigate_or_defer(window, cx, move |this, window, cx| {
                            let resource = data.summary.clone();
                            this.close_detail(cx);
                            this.visit_resource(&resource, cx);
                            this.show_loaded_detail(resource, None, Ok(data), window, cx);
                        });
                    }
                    Ok(_) => view.target = Fetch::Failed(MISSING),
                    Err(error) => {
                        view.target = Fetch::Failed(match error.kind {
                            AppErrorKind::Forbidden => "Permission denied for the involved object.",
                            AppErrorKind::NotFound => MISSING,
                            _ => "Could not read the involved object.",
                        })
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}
