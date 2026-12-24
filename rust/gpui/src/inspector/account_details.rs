//! The identity, ignored groups and next steps of a signed-in person. My Account and
//! a refused sign-in's notice both show them, as `IdentityFacts.svelte` and
//! `AccessRefusalDetails.svelte` do.
use super::account_text::{GROUPS_OVERAGE, ignored_group_text};
use super::settings_page::Observed;
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Tokens};
use crate::ui;
use gpui_kit::{Div, SharedString, div, prelude::*, px};
use kubecove_lib::models::{AccessRefusal, SignedInUser};

/// Numbers the ids of the detail text, so a parity step can find each line by its
/// position. `prefix` names the place, such as `remote-content-notice`.
pub(super) struct Details {
    prefix: String,
    next: usize,
}

impl Details {
    pub(super) fn new(prefix: &str) -> Self {
        Self {
            prefix: prefix.to_owned(),
            next: 0,
        }
    }

    fn id(&mut self) -> String {
        let id = format!("{}-detail-{}", self.prefix, self.next);
        self.next += 1;
        id
    }
}

/// A text element with its id and accessible label, the text a parity step reads.
pub(super) fn labeled(id: String, text: &str, element: Div) -> Observed {
    element
        .id(SharedString::from(id))
        .test_support()
        .aria_label(text.to_owned())
}

/// `User name`, `Issuer` and `Subject`: the facts an admin needs to create the user.
pub(super) fn identity_facts(
    details: &mut Details,
    user_name: &str,
    issuer: &str,
    subject: &str,
) -> Div {
    let rows = [
        ("User name", user_name),
        ("Issuer", issuer),
        ("Subject", subject),
    ];
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .min_w_0()
        .children(rows.into_iter().map(|(label, value)| {
            let label_id = details.id();
            let value_id = details.id();
            div()
                .flex()
                .items_start()
                .gap(px(16.))
                .min_w_0()
                .child(
                    labeled(label_id, label, ui::muted(ui::sm(label)))
                        .w(px(72.))
                        .flex_none(),
                )
                .child(
                    labeled(
                        value_id,
                        value,
                        ui::xs(value.to_owned()).line_height(px(20.)),
                    )
                    .font_family(MONO)
                    .flex_1()
                    .min_w_0()
                    .text_color(Tokens::foreground()),
                )
        }))
}

/// The user's ignored groups and the overage note, or nothing when there are none.
pub(super) fn ignored_groups(details: &mut Details, user: &SignedInUser) -> Option<Div> {
    if !user.groups_overage && user.ignored_groups.is_empty() {
        return None;
    }
    let heading_id = details.id();
    let mut block = div().flex().flex_col().gap(px(4.)).min_w_0().child(labeled(
        heading_id,
        "Ignored groups",
        ui::medium(ui::sm("Ignored groups")),
    ));
    if user.groups_overage {
        let id = details.id();
        block = block.child(labeled(
            id,
            GROUPS_OVERAGE,
            ui::muted(ui::sm(GROUPS_OVERAGE)),
        ));
    }
    for group in &user.ignored_groups {
        let text = ignored_group_text(&group.name, group.reason);
        let id = details.id();
        block = block.child(labeled(id, &text, ui::muted(ui::sm(text.clone()))));
    }
    Some(block)
}

/// What a person sends an admin: the next steps, the identity and the ignored groups.
pub(super) fn refusal_details(prefix: &str, refusal: &AccessRefusal) -> Div {
    let mut details = Details::new(prefix);
    let mut steps = div().flex().flex_col().gap(px(4.)).min_w_0();
    for step in &refusal.next_steps {
        let id = details.id();
        steps = steps.child(
            div()
                .flex()
                .items_start()
                .gap(px(8.))
                .min_w_0()
                .child(ui::sm("•"))
                .child(labeled(id, step, ui::sm(step.clone())).flex_1().min_w_0()),
        );
    }
    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .min_w_0()
        .child(steps)
        .child(identity_facts(
            &mut details,
            &refusal.user.user_name,
            &refusal.user.issuer,
            &refusal.user.subject,
        ));
    if let Some(groups) = ignored_groups(&mut details, &refusal.user) {
        body = body.child(groups);
    }
    body
}
