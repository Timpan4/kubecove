//! The group list above the map, the header's Group button and the table's
//! group chip, mirroring `TopologyGroupList.svelte`.

use super::groups::{ListRow, row_key, summary, workload_name};
use super::{Inspector, TopologyLoad};
use crate::inspector::overlay_motion::Tooltip;
use crate::model::kind_visual;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::topology::groups::{NO_WORKLOAD_LABEL, notes};
use crate::ui;
use gpui_kit::{
    AnyElement, Context, FontWeight, Role, SharedString, div, prelude::*, px, relative,
    uniform_list,
};
use kubecove_lib::models::ResourceTopology;

/// `ROW_HEIGHT` in `TopologyGroupList.svelte`.
const ROW_HEIGHT: f32 = 34.;
const SUMMARY_HEIGHT: f32 = 29.;
const HINT: &str = "Open a namespace and select a workload to draw it.";

impl Inspector {
    pub(super) fn group_toggle(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.groups_available() {
            return None;
        }
        let grouped = self.map_grouped();
        let label = "Group by namespace and workload";
        Some(
            ui::outline_button()
                .id("map-group-toggle")
                .test_support()
                .role(Role::Button)
                .aria_label(label)
                .aria_description(if grouped { "pressed" } else { "unpressed" })
                .h(px(28.))
                .px(px(8.))
                .cursor_pointer()
                .when(grouped, |button| button.bg(Tokens::secondary()))
                .child(ui::medium(ui::xs("Group")))
                .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_grouping(cx)))
                .into_any_element(),
        )
    }

    /// The chip that names the group the table is limited to. A click ends the limit.
    pub(in crate::inspector) fn table_group_chip(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let label = SharedString::from(self.map.groups.table_label()?.to_owned());
        let title = format!("Only {label}. Select to show all groups.");
        Some(
            ui::outline_button()
                .id("table-group")
                .test_support()
                .role(Role::Button)
                .aria_label(format!("Show all groups, not only {label}"))
                .aria_description(label.clone())
                .h(px(28.))
                .max_w(px(256.))
                .px(px(8.))
                .bg(Tokens::secondary())
                .cursor_pointer()
                .child(ui::medium(ui::xs(label)).min_w_0().truncate())
                .child(ui::icon("x", 14., Tokens::foreground()))
                .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.clear_table_group(cx)))
                .into_any_element(),
        )
    }

    /// The groups. They fill the panel until a workload is drawn below them.
    pub(super) fn group_list(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let counted = self.map.groups.counted.as_ref()?;
        let is_stale = self.map_is_stale();
        let fills = self.map_draws_nothing();
        let row_count = counted.rows.len();
        let summary = summary(&counted.groups, is_stale);
        let list = uniform_list(
            "topology-group-rows",
            row_count,
            cx.processor(
                move |this: &mut Inspector, range: std::ops::Range<usize>, _, cx| {
                    range
                        .filter_map(|position| this.group_list_row(position, is_stale, cx))
                        .collect::<Vec<_>>()
                },
            ),
        )
        .track_scroll(&self.map.groups.scroll)
        .flex_1()
        .min_h_0();

        let height = SUMMARY_HEIGHT + row_count as f32 * ROW_HEIGHT;
        Some(
            div()
                .id("topology-groups")
                .test_support()
                .role(Role::Group)
                .aria_label("Topology groups")
                .flex()
                .flex_col()
                .min_h_0()
                .when(fills, |list| list.flex_1())
                .when(!fills, |list| {
                    list.flex_none()
                        .h(px(height))
                        .max_h(relative(0.4))
                        .border_b_1()
                        .border_color(Tokens::border())
                })
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(px(SUMMARY_HEIGHT))
                        .px(px(12.))
                        .border_b_1()
                        .border_color(Tokens::border())
                        .child(
                            ui::muted(ui::text(
                                if fills {
                                    format!("{summary} · {HINT}")
                                } else {
                                    summary.clone()
                                },
                                11.,
                                16.,
                            ))
                            .id("topology-groups-summary")
                            .test_support()
                            .aria_label(summary)
                            .min_w_0()
                            .truncate(),
                        ),
                )
                .child(list)
                .into_any_element(),
        )
    }

    fn group_list_row(
        &self,
        position: usize,
        is_stale: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (Some(counted), TopologyLoad::Ready(topology)) =
            (&self.map.groups.counted, &self.map.topology)
        else {
            return None;
        };
        let row = *counted.rows.get(position)?;
        let group = counted.groups.namespaces.get(row.namespace)?;
        let key = row_key(&counted.groups, topology, row);
        let (label, objects, notes) = match row.workload {
            None => (
                SharedString::from(group.label().to_owned()),
                group.objects,
                notes(
                    group.objects,
                    group.hidden,
                    group.denied,
                    group.unavailable,
                    is_stale,
                ),
            ),
            Some(workload) => (
                SharedString::from(workload_name(topology, workload).to_owned()),
                workload.objects,
                notes(workload.objects, workload.hidden, 0, 0, is_stale),
            ),
        };
        let head = row.workload.and_then(|workload| workload.node());
        let is_drawn = head.is_some_and(|head| self.draws_branch(head));

        Some(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .w_full()
                .h(px(ROW_HEIGHT))
                .pr(px(8.))
                .when(is_drawn, |row| row.bg(Tokens::muted()))
                .hover(|row| row.bg(Tokens::muted()))
                .child(self.group_heading(row, &key, label.clone(), topology, is_drawn, cx))
                .when(!notes.is_empty(), |row| {
                    row.child(
                        ui::muted(ui::text(notes.clone(), 11., 16.))
                            .id(SharedString::from(format!("topology-group-notes:{key}")))
                            .test_support()
                            .aria_label(notes)
                            .min_w_0()
                            .truncate(),
                    )
                })
                .child(
                    ui::xs(objects.to_string())
                        .id(SharedString::from(format!("topology-group-objects:{key}")))
                        .test_support()
                        .aria_label(objects.to_string())
                        .flex_none()
                        .px(px(4.)),
                )
                .child(
                    ui::ghost_icon("table-2", 24., 14.)
                        .id(SharedString::from(format!("topology-group-open:{key}")))
                        .test_support()
                        .role(Role::Button)
                        .aria_label(format!("Open {label} in table"))
                        .flex_none()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_group_in_table(row, cx);
                        })),
                )
                .into_any_element(),
        )
    }

    /// The part of a row that opens a namespace or draws a workload. Everything
    /// outside the workloads has no single graph to draw, so its name is plain text.
    fn group_heading(
        &self,
        row: ListRow,
        key: &str,
        label: SharedString,
        topology: &ResourceTopology,
        is_drawn: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let heading = div()
            .id(SharedString::from(format!("topology-group:{key}")))
            .test_support()
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_center()
            .gap(px(6.));

        let Some(workload) = row.workload else {
            let counted = self.map.groups.counted.as_ref();
            let namespace = counted
                .and_then(|counted| counted.groups.namespaces.get(row.namespace))
                .and_then(|group| group.namespace.clone());
            let is_open = self.map.groups.open.as_ref() == Some(&namespace);
            let chevron = if is_open {
                "chevron-down"
            } else {
                "chevron-right"
            };
            return heading
                .role(Role::Button)
                .aria_label(label.clone())
                .aria_expanded(is_open)
                .pl(px(12.))
                .cursor_pointer()
                .child(ui::icon(chevron, 14., Tokens::muted_foreground()))
                .child(
                    ui::xs(label)
                        .font_weight(FontWeight::SEMIBOLD)
                        .min_w_0()
                        .truncate(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_map_namespace(namespace.clone(), cx);
                }))
                .into_any_element();
        };
        let Some(head) = workload.node() else {
            return heading
                .aria_label(label)
                .pl(px(32.))
                .child(ui::muted(ui::xs(NO_WORKLOAD_LABEL)).min_w_0().truncate())
                .into_any_element();
        };
        let kind = &topology.nodes[head].kind;
        let (icon, color) = kind_visual(kind);
        heading
            .role(Role::Button)
            .aria_label(format!("{kind}/{label}"))
            .aria_selected(is_drawn)
            .pl(px(32.))
            .cursor_pointer()
            .child(ui::icon(icon, 14., color))
            .child(ui::xs(label).min_w_0().truncate())
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_branch(head, cx)))
            .into_any_element()
    }
}
