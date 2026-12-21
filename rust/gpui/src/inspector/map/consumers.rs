use super::{Inspector, SelectionIdentity, Tokens, TopologyLoad, topology, ui};
use crate::model::kind_visual;
use crate::targets::TestSupportExt;
use gpui_kit::{
    AnyElement, Context, KeyDownEvent, Role, Window, div, prelude::*, px, uniform_list,
};

impl Inspector {
    fn toggle_consumers(&mut self, cx: &mut Context<Self>) {
        let key = self.detail.resource().map(SelectionIdentity::from);
        self.map.consumer_list = if self
            .map
            .consumer_list
            .as_ref()
            .is_some_and(|id| self.detail.resource().is_some_and(|r| id.matches(r)))
        {
            None
        } else {
            key
        };
        cx.notify();
    }

    pub(super) fn map_consumers(
        &self,
        view: &topology::View,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let n = view.consumers.len();
        let open = self
            .map
            .consumer_list
            .as_ref()
            .is_some_and(|id| self.detail.resource().is_some_and(|r| id.matches(r)));
        let label = format!("Used by {n} workload{}", if n == 1 { "" } else { "s" });
        let focus = self.map.consumer_focus.clone();
        let button = div()
            .id("map-consumers")
            .test_support()
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_expanded(open)
            .track_focus(&self.map.consumer_focus)
            .focus_visible(|s| s.bg(Tokens::muted()))
            .cursor_pointer()
            .flex()
            .items_center()
            .h(px(28.))
            .gap(px(6.))
            .px(px(12.))
            .hover(|s| s.bg(Tokens::muted()))
            .child(ui::icon(
                if open { "chevron-down" } else { "chevron-up" },
                14.,
                Tokens::muted_foreground(),
            ))
            .child(ui::semibold(ui::xs(label)))
            .on_click(cx.listener(move |this, _, window, cx| {
                focus.focus(window, cx);
                this.toggle_consumers(cx)
            }))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "enter" | "space")
                    || (open && event.keystroke.key.as_str() == "escape")
                {
                    this.toggle_consumers(cx);
                    cx.stop_propagation();
                }
            }));
        let bar = div()
            .relative()
            .flex()
            .flex_none()
            .border_t_1()
            .border_color(Tokens::border())
            .child(button);
        if !open {
            return bar.into_any_element();
        }
        let rows = uniform_list(
            "map-consumer-rows",
            n,
            cx.processor(
                |this: &mut Inspector, range: std::ops::Range<usize>, _, cx| {
                    let (Some(view), TopologyLoad::Ready(data)) =
                        (&this.map.cache, &this.map.topology)
                    else {
                        return Vec::new();
                    };
                    range
                        .filter_map(|index| {
                            let (id, usage) = view.consumers.get(index)?;
                            let resource = data.nodes.get(*id)?;
                            let (icon, color) = kind_visual(&resource.kind);
                            let id = *id;
                            Some(
                                div()
                                    .id(("map-consumer", id))
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label(format!(
                                        "{}/{} · {usage}",
                                        resource.kind, resource.name
                                    ))
                                    .flex()
                                    .cursor_pointer()
                                    .gap(px(8.))
                                    .items_center()
                                    .h(px(34.))
                                    .px(px(10.))
                                    .hover(|s| s.bg(Tokens::muted()))
                                    .child(ui::icon(icon, 14., color))
                                    .child(
                                        ui::semibold(ui::xs(resource.name.clone()))
                                            .min_w_0()
                                            .flex_1()
                                            .truncate(),
                                    )
                                    .child(ui::muted(ui::xs(usage.to_string())).truncate())
                                    .on_click(cx.listener(
                                        move |this, _, window: &mut Window, cx| {
                                            this.map.consumer_list = None;
                                            if let TopologyLoad::Ready(data) = &this.map.topology
                                                && let Some(resource) = data.nodes.get(id)
                                            {
                                                this.open_resource(
                                                    resource.summary.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }
                                        },
                                    )),
                            )
                        })
                        .collect()
                },
            ),
        )
        .h(px(n.min(5) as f32 * 34.));
        bar.child(
            div()
                .absolute()
                .bottom(px(28.))
                .left(px(8.))
                .w(px(440.))
                .max_w_full()
                .bg(Tokens::card())
                .rounded(px(8.))
                .border_1()
                .border_color(Tokens::border())
                .shadow_lg()
                .occlude()
                .child(rows),
        )
        .into_any_element()
    }
}
