use super::{
    Filter, Hit, Inspector,
    view::{blue, dim},
};
use crate::focus_reveal::RevealFocusExt as _;
use crate::{targets::TestSupportExt, theme::Tokens, ui};
use gpui_kit::{
    AnyElement, Context, FontWeight, HighlightStyle, Hsla, Role, SharedString, StyledText, div,
    prelude::*, px, relative, rgb,
};

fn highlighted(text: String, term: &str) -> StyledText {
    let ranges = crate::logs::highlight_ranges(&text, term);
    let style = HighlightStyle {
        color: Some(blue()),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    };
    StyledText::new(text).with_highlights(ranges.into_iter().map(|range| (range, style)))
}

impl Inspector {
    pub(super) fn palette_list(&mut self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let mut children = Vec::new();
        let mut previous = None;
        let term = self.palette.query.read(cx).value().trim().to_lowercase();
        for (position, &hit) in self.palette.hits.iter().enumerate() {
            let group = hit.group();
            if self.palette.filter == Filter::All && previous != Some(group) {
                let label = if group == Filter::Views {
                    "Go to"
                } else {
                    group.label()
                };
                if previous.is_some() {
                    children.push(div().h(px(7.)).flex_none().into_any_element());
                }
                children.push(
                    ui::medium(ui::xs(label))
                        .id(SharedString::from(format!("palette-heading:{label}")))
                        .test_support()
                        .aria_label(label)
                        .flex_none()
                        .h(px(35.))
                        .px(px(11.))
                        .pt(px(11.))
                        .text_color(dim())
                        .when(previous.is_some(), |d| {
                            d.border_t_1().border_color(Tokens::border())
                        })
                        .into_any_element(),
                );
                previous = Some(group);
            }
            children.push(self.palette_item(hit, position, compact, &term, cx));
        }
        let empty = children.is_empty();
        let (ready, message) = if self
            .palette
            .filter
            .shows(Filter::Resources, !term.is_empty())
        {
            let loading = self
                .loading
                .phase("palette-search", self.palette.search.loading());
            let message = if loading.shown() {
                Some("Loading resources...".into())
            } else {
                self.palette.search.message().filter(|_| loading.ready())
            };
            (loading.ready(), message)
        } else {
            (true, None)
        };
        div()
            .id("palette-list")
            .test_support()
            .min_h_0()
            .min_w_0()
            .flex_1()
            .px(px(8.))
            .py(px(2.))
            .overflow_y_scroll()
            .track_scroll(&self.palette.scroll)
            .children(children)
            .when(empty && ready, |d| {
                d.child(
                    ui::muted(ui::sm("No results found."))
                        .id("palette-empty")
                        .test_support()
                        .aria_label("No results found.")
                        .py(px(24.))
                        .text_center(),
                )
                .child(
                    ui::xs("Reset search")
                        .id("palette-reset")
                        .test_support()
                        .role(Role::Button)
                        .aria_label("Reset search")
                        .text_center()
                        .text_color(blue())
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.palette.filter = Filter::All;
                            this.palette.query.update(cx, |input, cx| {
                                input.set_value("", window, cx);
                                input.focus(window, cx);
                            });
                            this.refresh_palette(cx);
                        })),
                )
            })
            .when_some(message, |d, m| d.child(ui::muted(ui::xs(m)).p(px(12.))))
            .into_any_element()
    }

    fn palette_item(
        &self,
        hit: Hit,
        position: usize,
        compact: bool,
        term: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = &self.palette;
        let info = self.palette_row(hit);
        let active = state.active == Some(position);
        let color: Hsla = match hit.group() {
            Filter::Resources => rgb(crate::design::tokens::PALETTE_RESOURCES).into(),
            Filter::Namespaces => rgb(crate::design::tokens::PALETTE_NAMESPACES).into(),
            Filter::Views => rgb(crate::design::tokens::PALETTE_VIEWS).into(),
            _ if active => blue(),
            _ => rgb(crate::design::tokens::PALETTE_ICON).into(),
        };
        let resource = matches!(hit, Hit::Resource(_));
        let stacked = resource && (state.preview || compact);
        let meta = ui::xs(info.meta)
            .min_w_0()
            .truncate()
            .text_color(if active {
                rgb(crate::design::tokens::PALETTE_HINT).into()
            } else {
                dim()
            });
        let text = div()
            .min_w_0()
            .flex_1()
            .flex()
            .gap(px(3.))
            .when(stacked, |d| d.flex_col())
            .when(!stacked, |d| d.items_center())
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .child(highlighted(info.title, term))
                    .min_w_0()
                    .truncate()
                    .when(!stacked, |d| d.flex_1()),
            )
            .when(!matches!(hit, Hit::Namespace(_)) || !state.preview, |d| {
                d.child(meta.when(!stacked, |d| d.max_w(relative(0.6))))
            });
        let revision = state.revision;
        div()
            .id(SharedString::from(state.hit_id(hit)))
            .pointer_target()
            .role(Role::ListBoxOption)
            .aria_label(state.hit_label(hit).to_owned())
            .aria_selected(active)
            .when_some(
                if let Hit::Resource(index) = hit {
                    Some(&state.resources[index])
                } else {
                    None
                },
                |d, row| {
                    d.aria_description(format!(
                        "{} {}",
                        row.kind,
                        row.namespace.as_deref().unwrap_or_default()
                    ))
                },
            )
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(10.))
            .h(px(if stacked { 50. } else { 43. }))
            .rounded(px(7.))
            .cursor_pointer()
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .when(active, |d| {
                d.bg(rgb(crate::design::tokens::PALETTE_SELECTION))
                    .border_color(rgb(crate::design::tokens::PALETTE_STROKE))
            })
            .when(!active, |d| {
                d.hover(|d| d.bg(gpui_kit::white().opacity(0.05)))
            })
            .child(
                div()
                    .size(px(27.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(color.opacity(0.09))
                    .child(ui::icon(info.icon, 17., color)),
            )
            .child(text)
            .when(active && !state.preview, |d| {
                d.child(ui::text("↵", 16., 20.).text_color(blue()))
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.palette.revision != revision {
                    return;
                }
                if this.palette.preview {
                    this.palette.active = Some(position);
                    this.reveal_palette_selection();
                    this.palette
                        .query
                        .update(cx, |input, cx| input.focus(window, cx));
                    cx.notify();
                } else {
                    this.choose(hit, window, cx);
                }
            }))
            .into_any_element()
    }

    pub(super) fn preview_pane(
        &self,
        position: usize,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hit = self.palette.hits[position];
        let revision = self.palette.revision;
        let row = self.palette_row(hit);
        let info = self.palette_preview(hit);
        div()
            .id("palette-preview")
            .test_support()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(8.))
            .when(!compact, |d| d.w(relative(0.46)).border_l_1().p(px(20.)))
            .when(compact, |d| {
                d.w_full().max_h(relative(0.55)).border_t_1().p(px(10.))
            })
            .border_color(Tokens::border())
            .bg(gpui_kit::white().opacity(0.015))
            .overflow_y_scroll()
            .when(!compact, |d| {
                d.child(ui::icon(row.icon, 26., blue()).flex_none())
            })
            .child(
                ui::semibold(ui::text(
                    row.title.clone(),
                    if compact { 15. } else { 19. },
                    23.,
                ))
                .id("palette-preview-title")
                .test_support()
                .aria_label(row.title)
                .flex_none()
                .min_w_0(),
            )
            .when(!compact, |d| {
                d.child(
                    ui::text(info.description, crate::design::tokens::BODY, 19.)
                        .text_color(dim())
                        .flex_none(),
                )
            })
            .children(info.fields.into_iter().map(|(key, value)| {
                div()
                    .flex()
                    .flex_none()
                    .gap(px(8.))
                    .pt(px(5.))
                    .border_t_1()
                    .border_color(Tokens::border())
                    .child(ui::xs(key).text_color(dim()).flex_none())
                    .child(ui::xs(value).min_w_0().flex_1().text_right())
            }))
            .child(
                div()
                    .id("palette-preview-open")
                    .test_support()
                    .role(Role::Button)
                    .aria_label(info.open)
                    .flex()
                    .flex_none()
                    .mt_auto()
                    .items_center()
                    .justify_center()
                    .gap(px(9.))
                    .h(px(35.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .bg(blue())
                    .text_color(rgb(crate::design::tokens::PALETTE_INK))
                    .hover(|d| d.bg(rgb(crate::design::tokens::PALETTE_HOVER)))
                    .child(ui::semibold(ui::text(
                        info.open,
                        crate::design::tokens::BODY,
                        18.,
                    )))
                    .child("↵")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.palette.active == Some(position)
                            && this.palette.revision == revision
                        {
                            this.choose(hit, window, cx);
                        }
                    })),
            )
            .reveal_focus()
            .into_any_element()
    }
}
