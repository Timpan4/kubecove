//! "Findings" and "Certificates": one row for each object. A row opens its object in the context it
//! was read from.

use super::rows::{self, Row};
use super::{ROWS, parts};
use crate::inspector::Inspector;
use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui;
use gpui_kit::{AnyElement, Context, Div, Role, SharedString, Window, div, prelude::*, px};
use kubecove_lib::models::{DeliveryObjectRef, FleetContextReport};

/// One of the two lists.
struct Objects<'a> {
    rows: Vec<Row<'a>>,
    /// Rows that were read, also those behind the button for more.
    total: usize,
    /// Rows the backend left out.
    omitted: usize,
    notes: Vec<String>,
    /// What an empty list says.
    empty: &'static str,
    /// Names the list in ids: `findings` or `certificates`.
    id: &'static str,
}

impl Inspector {
    pub(super) fn open_fleet_object(
        &mut self,
        object: &DeliveryObjectRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_resource_on(rows::object_resource(object), None, window, cx);
    }

    pub(super) fn fleet_findings_region(&self, cx: &mut Context<Self>) -> AnyElement {
        let slots = self.shown_fleet();
        let reports: Vec<_> = slots.iter().filter_map(|slot| slot.report()).collect();
        let total: usize = reports.iter().map(|report| report.findings.len()).sum();
        let notes = rows::missing_notes(&slots, rows::FINDING_AREAS);
        // Zero is a result only when nothing is missing.
        let (heading, empty) = if total == 0 && !notes.is_empty() {
            ("Findings".to_owned(), "No findings in what was read.")
        } else {
            (format!("Findings {total}"), "No findings.")
        };
        let body = self.fleet_objects(
            Objects {
                rows: rows::finding_rows(&reports, self.fleet.findings),
                total,
                omitted: omitted(&reports, |report| report.findings_omitted),
                notes,
                empty,
                id: "findings",
            },
            |this| this.fleet.findings += ROWS,
            cx,
        );
        parts::region("Findings", heading, vec![], body)
    }

    pub(super) fn fleet_certificates_region(&self, cx: &mut Context<Self>) -> AnyElement {
        let slots = self.shown_fleet();
        let reports: Vec<_> = slots.iter().filter_map(|slot| slot.report()).collect();
        let ask = !self.unread_tls_contexts().is_empty();
        let actions = ask.then(|| {
            parts::action("fleet-read-tls", Some("key-round"), "Read TLS Secrets")
                .on_click(cx.listener(|this, _, window, cx| this.ask_fleet_tls(window, cx)))
                .into_any_element()
        });
        let body = self.fleet_objects(
            Objects {
                rows: rows::certificate_rows(&reports, self.fleet.certificates),
                total: reports.iter().map(|report| report.certificates.len()).sum(),
                omitted: omitted(&reports, |report| report.certificates_omitted),
                notes: rows::certificate_notes(&slots, |slot| self.reading_fleet_tls(slot)),
                empty: "No certificate in what was read.",
                id: "certificates",
            },
            |this| this.fleet.certificates += ROWS,
            cx,
        );
        parts::region(
            "Certificates",
            "Certificates".into(),
            actions.into_iter().collect(),
            body,
        )
    }

    /// The shown contexts whose TLS Secrets nobody asked for.
    pub(super) fn unread_tls_contexts(&self) -> Vec<String> {
        self.shown_fleet()
            .into_iter()
            .map(|slot| &slot.context)
            .filter(|context| !self.fleet.tls_contexts.contains(*context))
            .cloned()
            .collect()
    }

    fn fleet_objects(
        &self,
        objects: Objects<'_>,
        more: fn(&mut Self),
        cx: &mut Context<Self>,
    ) -> Div {
        let Objects {
            rows,
            total,
            omitted,
            notes,
            empty,
            id,
        } = objects;
        let hidden = total - rows.len();
        let mut list = parts::stack(2.);
        for row in rows {
            list = list.child(object_row(row, cx));
        }
        parts::stack(8.)
            .children(parts::notes(&format!("fleet-{id}-note"), notes))
            .when(total == 0, |body| {
                body.child(parts::text(
                    format!("fleet-{id}-empty"),
                    empty.into(),
                    Tokens::muted_foreground(),
                ))
            })
            .child(list)
            .when(hidden > 0, |body| {
                let label = format!("Show {} more of {hidden}", hidden.min(ROWS));
                body.child(div().flex().child(
                    parts::action(format!("fleet-{id}-more"), None, label).on_click(cx.listener(
                        move |this, _, _, cx| {
                            more(this);
                            cx.notify();
                        },
                    )),
                ))
            })
            .when(omitted > 0, |body| {
                body.child(parts::text(
                    format!("fleet-{id}-omitted"),
                    format!("{omitted} more are not listed."),
                    Palette::amber300(),
                ))
            })
    }
}

fn omitted(reports: &[&FleetContextReport], count: impl Fn(&FleetContextReport) -> usize) -> usize {
    reports.iter().map(|report| count(report)).sum()
}

fn object_row(row: Row<'_>, cx: &mut Context<Inspector>) -> AnyElement {
    let label = row.label();
    let object = row.object.clone();
    let place = match &object.namespace {
        Some(namespace) => format!("{} in {namespace}", object.kind),
        None => object.kind.clone(),
    };
    div()
        .id(SharedString::from(row.id))
        .test_support()
        .role(Role::Button)
        .aria_label(label)
        .cursor_pointer()
        .flex()
        .flex_col()
        .gap(px(4.))
        .min_w_0()
        .px(px(12.))
        .py(px(8.))
        .rounded(px(8.))
        .hover(|row| row.bg(Tokens::muted().opacity(0.4)))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(8.))
                .gap_y(px(4.))
                .child(ui::status_badge(row.tone, row.state))
                .child(ui::medium(ui::sm(object.name.clone())).min_w_0())
                .child(ui::muted(ui::xs(place)).min_w_0())
                .child(
                    ui::medium(ui::xs(object.cluster.clone()))
                        .min_w_0()
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(Tokens::border()),
                ),
        )
        .child(ui::xs(row.details.join(" · ")).min_w_0())
        .on_click(cx.listener(move |this, _, window, cx| {
            this.open_fleet_object(&object, window, cx);
        }))
        .into_any_element()
}
