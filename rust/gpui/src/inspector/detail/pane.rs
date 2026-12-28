//! The detail pane: its resize separator, header, tab strip and open tab.
use super::*;
use crate::focus_reveal::RevealFocusExt as _;

impl Inspector {
    /// Moves the pane's edge with the pointer while the separator is held.
    pub(in crate::inspector) fn drag_detail_pane(
        &mut self,
        event: &MouseMoveEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.detail_dragging {
            return;
        }
        if !event.dragging() {
            self.detail_dragging = false;
            return;
        }
        let percent = self.detail_percent_at(window, f32::from(event.position.x));
        self.set_detail_percent(percent);
        cx.notify();
    }

    /// `DetailPanelFrame.svelte`: the `w-2` resize separator (a centered
    /// `w-px bg-border/70` line under an `h-8 w-1` grip), then the `aside`.
    /// Pointer drag and the arrow, Home and End keys resize it.
    /// Below `xl` the `aside` covers the page and cannot be resized.
    pub(in crate::inspector) fn detail_pane(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> [Option<AnyElement>; 2] {
        let compact = super::super::resources::compact(window);
        let handle = div()
            .id("detail-resize")
            .test_support()
            .track_focus(&self.detail_resize)
            .tab_stop(true)
            .role(gpui_kit::Role::Splitter)
            .cursor_col_resize()
            .aria_label("Resize details panel")
            .aria_numeric_value(f64::from(
                super::super::resources::detail_percent(self).round(),
            ))
            // Mirrors the numeric value as text, the only value the parity driver can read.
            .aria_value(format!(
                "{}",
                super::super::resources::detail_percent(self).round()
            ))
            .focus_visible(|style| style.bg(Tokens::border().opacity(0.5)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.detail_dragging = true),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if this.resize_detail_key(event.keystroke.key.as_str()) {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(8.))
            .h_full()
            .child(div().w(px(1.)).h_full().bg(Tokens::border().opacity(0.7)))
            .child(
                div()
                    .absolute()
                    .w(px(4.))
                    .h(px(32.))
                    .rounded_full()
                    .bg(Tokens::border())
                    .opacity(0.7),
            );
        // The pane renders only while a resource is open, so switching rows
        // does not replay the enter. Keep the header and tab controls mounted
        // while the first transparent frame establishes the split layout.
        let motion = self
            .overlay_motion
            .sample(super::super::overlay_motion::Overlay::Detail, true);
        let width = super::super::resources::detail_width(self, window);
        let aside = div()
            .map(|aside| {
                if compact {
                    aside.absolute().inset_0().occlude().shadow_xl()
                } else {
                    aside.flex_none().w(px(width)).h_full()
                }
            })
            .border_l_1()
            .border_color(Tokens::border())
            // `ResourceInspector.svelte`: `bg-surface-1` (= card).
            .bg(Tokens::card())
            .child(self.detail_view(
                width,
                window.viewport_size().height < px(600.),
                motion.is_some_and(|shown| shown.starts_hidden),
                cx,
            ));
        let aside = match motion {
            Some(shown) => shown.surface(aside).into_any_element(),
            None => aside.into_any_element(),
        };
        [
            (!compact).then(|| handle.into_any_element()),
            Some(crate::frame_profile::element("detail", aside)),
        ]
    }

    fn detail_view(
        &self,
        width: f32,
        short: bool,
        starts_hidden: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (name, subtitle) = match &self.detail {
            Detail::Closed => return div().into_any_element(),
            Detail::Loading(loading) => {
                (loading.resource.name.clone(), loading.resource.kind.clone())
            }
            Detail::Ready(detail) => {
                let summary = &detail.data.summary;
                (
                    summary.name.clone(),
                    format!(
                        "{} / {}",
                        summary.kind,
                        summary.namespace.as_deref().unwrap_or("Cluster")
                    ),
                )
            }
            Detail::Failed(_) => ("Resource".into(), String::new()),
        };
        let active = match &self.detail {
            Detail::Ready(detail) => Some(detail.tab),
            Detail::Loading(loading) => loading.tab,
            _ => None,
        };
        let resource = self.detail.resource().cloned();
        let context_badge = resource.as_ref().map(|resource| {
            ui::truncated_outline_badge(resource.cluster.clone(), px((width * 0.32).min(160.)))
                .min_w_0()
                .id("detail-context")
                .test_support()
                .aria_label(format!("Context: {}", resource.cluster))
        });
        let header = div()
            .flex()
            .items_start()
            .justify_between()
            .gap(px(8.))
            .px(px(16.))
            .py(px(12.))
            .border_b_1()
            .border_color(Tokens::border())
            .child(
                div()
                    .min_w_0()
                    .child(ui::semibold(ui::sm(name)).truncate())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .min_w_0()
                            .child(ui::muted(ui::xs(subtitle)).truncate())
                            .children(context_badge),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(4.))
                    .child(ui::ghost_icon("pin", 24., 14.))
                    .child(
                        ui::ghost_icon("x", 24., 14.)
                            .id("close-detail")
                            .test_support()
                            .aria_label("Close resource details")
                            .role(gpui_kit::Role::Button)
                            .tab_index(0)
                            .focus_visible(|style| style.bg(Tokens::muted()))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_detail_to_table(window, cx);
                            })),
                    ),
            );
        // `TabsTrigger.svelte`: one line under the row slides to the active tab.
        let line = control_motion::Slide::new();
        let tabs = div()
            .relative()
            .flex()
            .flex_wrap()
            .items_center()
            .min_h(px(32.))
            .p(px(3.))
            .gap(px(4.))
            .child(
                line.indicator(
                    "tab-line",
                    TABS.iter()
                        .position(|(tab, ..)| active == Some(*tab))
                        .unwrap_or_default(),
                    Tokens::foreground(),
                )
                .line(px(2.), px(2.)),
            )
            .children(
                TABS.iter()
                    .filter(|(tab, ..)| {
                        resource
                            .as_ref()
                            .is_none_or(|resource| available(*tab, resource))
                    })
                    .map(|(tab, id, label)| {
                        let selected = active == Some(*tab);
                        let tab = *tab;
                        let trigger = div()
                            .id(*id)
                            .test_support()
                            .role(gpui_kit::Role::Tab)
                            .aria_selected(selected)
                            .relative()
                            .flex()
                            .items_center()
                            .h(px(25.))
                            .px(px(6.))
                            .cursor_pointer()
                            .child(ui::medium(ui::xs(*label)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.set_tab(tab, window, cx)
                            }));
                        // The text follows `transition-[color,…]`.
                        let trigger = control_motion::eased(
                            gpui_kit::SharedString::from(format!("tab:{id}")),
                            selected,
                            move |on| {
                                let foreground = Tokens::foreground();
                                trigger.text_color(control_motion::mix(
                                    foreground.opacity(0.6),
                                    foreground,
                                    on,
                                ))
                            },
                        );
                        line.option(selected, trigger)
                    }),
            );
        let loading = self
            .loading
            .phase("detail", matches!(self.detail, Detail::Loading(_)));
        let body: AnyElement = match &self.detail {
            Detail::Closed => unreachable!("closed detail returned early"),
            _ if loading.shown() => {
                ui::muted(ui::xs("Loading resource details...")).into_any_element()
            }
            Detail::Loading(_) => div().into_any_element(),
            _ if !loading.ready() => div().into_any_element(),
            Detail::Failed(failed) => {
                let permission =
                    friendly_error::resource_permission(&failed.resource, "get").map(|target| {
                        feedback::Permission {
                            cluster: failed.resource.cluster.clone(),
                            target,
                        }
                    });
                self.friendly_failure(
                    "detail-error",
                    Some(failed.error.kind),
                    &failed.error.message,
                    friendly_error::Context {
                        operation: Some(friendly_error::Operation::ResourceDetailsRead),
                        fallback_title: Some("Failed to load details"),
                        credential: failed.error.credential.as_deref(),
                        ..Default::default()
                    },
                    permission,
                    cx,
                )
            }
            Detail::Ready(detail) => {
                let summary = &detail.data.summary;
                let identity = format!(
                    "{} {} {}",
                    summary.kind,
                    summary.namespace.as_deref().unwrap_or("Cluster"),
                    summary.name
                );
                let content: AnyElement = match detail.tab {
                    DetailTab::Details if starts_hidden => div().into_any_element(),
                    DetailTab::Details => div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .children(super::super::delivery_trace::replaced_notice(detail))
                        // `@xs:grid-cols-[7rem_minmax(0,1fr)]` inside the section's padding.
                        .child(details_tab(self, detail, width, width - 58. < 320., cx))
                        .into_any_element(),
                    DetailTab::Forward => self.forward_tab(cx).into_any_element(),
                    DetailTab::Exec => self.exec_view(cx),
                    DetailTab::Events => events_tab(
                        detail,
                        self.persisted.preferences.timestamp_timezone,
                        &self.loading,
                        cx,
                    ),
                    DetailTab::Logs => self.logs_tab(detail, cx),
                    DetailTab::Revisions => revisions_tab(detail, width - 25., &self.loading, cx),
                    DetailTab::Argo => div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .children(super::super::gitops_definitions::edit_button(detail, cx))
                        .children(self.delivery_pointer(detail, cx))
                        .child(self.argo_detail_tab(detail, cx))
                        .into_any_element(),
                    // A Flux object has no other actions.
                    DetailTab::Actions => {
                        self.flux_operations_section(detail, cx).unwrap_or_else(|| {
                            let actions = actions_tab(detail, &self.loading, cx);
                            super::super::node_drain::above(self, detail, actions, cx)
                        })
                    }
                    DetailTab::Yaml => {
                        yaml_tab(self, detail, &self.persisted.preferences, cx).into_any_element()
                    }
                };
                let content = crate::frame_profile::element(
                    match detail.tab {
                        DetailTab::Details => "detail.details",
                        DetailTab::Forward => "detail.forward",
                        DetailTab::Exec => "detail.exec",
                        DetailTab::Events => "detail.events",
                        DetailTab::Logs => "detail.logs",
                        DetailTab::Revisions => "detail.revisions",
                        DetailTab::Argo => "detail.argo",
                        DetailTab::Actions => "detail.actions",
                        DetailTab::Yaml => "detail.yaml",
                    },
                    content,
                );
                // The whole body replaces the detail indicator; a tab's
                // content replaces that tab's own.
                let reveal = self.loading.reveal("detail").or_else(|| {
                    self.loading.reveal(match detail.tab {
                        DetailTab::Events => "events",
                        DetailTab::Revisions => "revisions",
                        _ => return None,
                    })
                });
                div()
                    .flex()
                    .flex_col()
                    .when_else(
                        matches!(detail.tab, DetailTab::Yaml | DetailTab::Logs),
                        |body| body.flex_grow_1().flex_shrink_0(),
                        |body| body.flex_1().min_h_0(),
                    )
                    .when_some(reveal, |body, opacity| body.opacity(opacity))
                    .when(
                        matches!(
                            detail.tab,
                            DetailTab::Details
                                | DetailTab::Events
                                | DetailTab::Argo
                                | DetailTab::Forward
                                | DetailTab::Revisions
                        ) || (detail.tab == DetailTab::Exec && !self.inline_exec())
                            || (detail.tab == DetailTab::Actions
                                && (detail.flux_operations.is_some()
                                    || super::super::node_drain::shows(detail))),
                        |body| body.flex_none(),
                    )
                    .child(
                        div()
                            .id("detail-identity")
                            .test_support()
                            .aria_label(identity)
                            .absolute()
                            .size_0(),
                    )
                    .when(
                        matches!(detail.tab, DetailTab::Details | DetailTab::Events),
                        |body| {
                            body.children(
                                [
                                    (
                                        "events-watch-warning",
                                        "Events watch failed",
                                        &detail.events.watch_error,
                                    ),
                                    (
                                        "events-refresh-warning",
                                        "Events refresh failed",
                                        &detail.events.refresh_error,
                                    ),
                                ]
                                .into_iter()
                                .filter_map(
                                    |(id, heading, error)| {
                                        let message = SharedString::from(format!(
                                            "{heading}: {}",
                                            error.as_ref()?
                                        ));
                                        Some(
                                            ui::muted(ui::xs(message.clone()))
                                                .id(id)
                                                .test_support()
                                                .aria_label(message),
                                        )
                                    },
                                ),
                            )
                        },
                    )
                    .child(content)
                    .into_any_element()
            }
        };
        let scroll = match &self.detail {
            Detail::Ready(detail) => Some(&detail.scroll),
            _ => None,
        };
        // Keep the content origin stable across resizes. Tighten the rail's
        // padding in short windows without reparenting it into the scroller.
        let tabs = div()
            .flex_none()
            .pl(px(16.))
            .pr(px(8.))
            .when(!short, |rail| rail.pt(px(16.)).pb(px(12.)))
            .child(tabs);
        div()
            .id("detail")
            .flex()
            .flex_col()
            .size_full()
            // `ResourceInspector.svelte`: `section bg-surface-1`.
            .bg(Tokens::card())
            .child(header.flex_none())
            .child(tabs)
            .child(
                div()
                    .id("detail-body")
                    .test_support()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    // The web capture shows content 8px from the panel's right
                    // edge despite `p-4`; the rest of the inset is the panel frame.
                    .pb(px(16.))
                    .pl(px(16.))
                    .pr(px(8.))
                    .child(body)
                    .map(|body| match scroll {
                        Some(scroll) => body.reveal_focus_in(scroll),
                        None => body.reveal_focus(),
                    }),
            )
            .into_any_element()
    }
}
