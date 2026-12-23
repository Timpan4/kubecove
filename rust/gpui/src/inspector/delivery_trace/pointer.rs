//! What holds an Application, on its Argo CD tab, mirroring `DeliveryPointer.svelte`. It shows the
//! trace of the Delivery section on Details and never reads its own.

use super::{DetailTab, Inspector, ResourceDetail, described_notice, inspect_action, state_badge};
use crate::inspector::controls::{Variant, button};
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{AnyElement, Context, div, prelude::*, px};

impl Inspector {
    /// The pointer, or `None` for an Application that no delivery trace covers.
    pub(in crate::inspector) fn delivery_pointer(
        &self,
        detail: &ResourceDetail,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let delivery = detail.delivery.as_ref()?;
        let query = &delivery.query;
        let loading = self.loading.phase("delivery", query.pending());
        let trace = query.data().filter(|_| loading.ready());
        let view =
            trace.map(|trace| delivery.view(trace, self.persisted.preferences.timestamp_timezone));
        let blockers = view.as_deref().map_or(&[][..], |view| &view.blockers);
        let failed = loading.ready() && query.failure().or_else(|| query.refresh_error()).is_some();
        let mut card = div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(8.))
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
                    .w_full()
                    .child(ui::muted(ui::caps("Delivery", 12.)))
                    .children(
                        trace
                            .map(|trace| state_badge(trace.state, "delivery-pointer-state".into())),
                    )
                    .child(div().flex_1())
                    .child(
                        button(Variant::Ghost, 24., false)
                            .id("delivery-pointer-show")
                            .test_support()
                            .aria_label("Show delivery")
                            .child("Show delivery")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_tab(DetailTab::Details, window, cx)
                            })),
                    ),
            );
        if loading.shown() {
            card = card.child(ui::muted(ui::xs("Loading delivery")));
        }
        if failed {
            card = card.child(ui::xs(if trace.is_some() {
                "Delivery could not be refreshed. This is the last read."
            } else {
                "Delivery could not be read."
            }));
        }
        card = card.children(
            trace.and_then(|trace| described_notice(detail, trace, "delivery-pointer-described")),
        );
        if let [blocker, rest @ ..] = blockers {
            let title = match &blocker.next_eligible {
                Some(eligible) => format!("{} · {eligible}", blocker.title),
                None => blocker.title.clone(),
            };
            let message = blocker.message.clone();
            card = card
                .child(
                    ui::semibold(ui::xs(title.clone()))
                        .w_full()
                        .min_w_0()
                        .id("delivery-pointer-title")
                        .test_support()
                        .aria_label(title),
                )
                .child(
                    ui::xs(message.clone())
                        .w_full()
                        .min_w_0()
                        .id("delivery-pointer-message")
                        .test_support()
                        .aria_label(message),
                )
                .when_some(blocker.note.clone(), |card, note| {
                    card.child(ui::muted(ui::xs(note)).w_full().min_w_0())
                })
                .when(!rest.is_empty(), |card| {
                    card.child(ui::muted(ui::xs(format!(
                        "{} more under Show delivery",
                        rest.len()
                    ))))
                })
                .children(inspect_action(
                    "delivery-pointer-inspect".into(),
                    &blocker.inspect,
                    cx,
                ));
        } else if let Some(trace) = trace {
            card = card.child(ui::xs(trace.summary.clone()).w_full().min_w_0());
        }
        Some(
            card.id("delivery-pointer")
                .test_support()
                .aria_label("Delivery status")
                .into_any_element(),
        )
    }
}
