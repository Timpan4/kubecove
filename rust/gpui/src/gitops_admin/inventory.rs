//! The administration of Argo CD and Flux. A user without access sees only the reason.

use super::super::Inspector;
use super::model::{self, Part, Row, Section};
use super::{line, region};
use crate::gitops_surface::Provider;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{AnyElement, Context, Div, Role, SharedString, div, prelude::*, px};
use kubecove_lib::models::{ArgoAdminInstance, GitOpsAdminAccess};

/// The only text of a denied panel.
fn denied(id: String, access: &GitOpsAdminAccess) -> AnyElement {
    let reason = access.reason.clone().unwrap_or_else(|| {
        format!(
            "Administration needs {}. Access to Applications does not include it.",
            access.required_permission
        )
    });
    line(id, reason)
}

fn notes(provider: &str, notes: Vec<String>) -> Vec<AnyElement> {
    notes
        .into_iter()
        .enumerate()
        .map(|(index, note)| line(format!("gitops-admin-note:{provider}:{index}"), note))
        .collect()
}

fn panel(provider: &str, body: Vec<AnyElement>) -> AnyElement {
    let title = format!("{provider} administration");
    region(format!("gitops-admin-panel:{provider}"), title.clone())
        .test_support()
        .role(Role::Region)
        .aria_label(title)
        .children(body)
        .into_any_element()
}

impl Inspector {
    pub(super) fn argo_admin_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let name = Provider::Argo.label();
        let query = &self.gitops_admin.argo;
        let (status, ready) = self.admin_read_state(
            query,
            "gitops-admin-argo-loading",
            "Loading Argo CD administration",
            (
                "Argo CD administration could not load",
                "Argo CD administration could not refresh",
            ),
            cx,
        );
        let mut body: Vec<AnyElement> = status.into_iter().collect();
        if let Some(found) = query.data().filter(|_| ready) {
            let instances = &found.instances;
            body.extend(
                instances
                    .iter()
                    .map(|instance| self.argo_instance(instance, cx)),
            );
            if instances.is_empty() || instances.iter().any(|instance| instance.access.allowed) {
                let absent =
                    model::provider_note(name, found.state).filter(|_| instances.is_empty());
                let lines = absent
                    .into_iter()
                    .chain(model::gaps(&found.read_gaps))
                    .collect();
                body.extend(notes(name, lines));
            }
        }
        (!body.is_empty()).then(|| panel(name, body))
    }

    fn argo_instance(&self, instance: &ArgoAdminInstance, cx: &mut Context<Self>) -> AnyElement {
        let namespace = &instance.namespace;
        let own_name = instance
            .instance
            .as_deref()
            .filter(|name| name != namespace);
        let version = instance.version.as_deref().unwrap_or("Version unknown");
        let title: Vec<_> = [Some(namespace.as_str()), own_name, Some(version)]
            .into_iter()
            .flatten()
            .collect();
        let title = title.join(" · ");
        let header = ui::medium(ui::xs(title.clone()))
            .id(SharedString::from(format!(
                "gitops-admin-instance:{namespace}"
            )))
            .test_support()
            .aria_label(title);
        let body = div().flex().flex_col().gap(px(12.)).child(header);
        if !instance.access.allowed {
            let id = format!("gitops-admin-denied:{}:{namespace}", Provider::Argo.label());
            return body.child(denied(id, &instance.access)).into_any_element();
        }
        body.children(
            model::argo_sections(instance)
                .iter()
                .map(|section| self.admin_section(Provider::Argo, namespace, section, cx)),
        )
        .into_any_element()
    }

    pub(super) fn flux_admin_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let name = Provider::Flux.label();
        let query = &self.gitops_admin.flux;
        let (status, ready) = self.admin_read_state(
            query,
            "gitops-admin-flux-loading",
            "Loading Flux administration",
            (
                "Flux administration could not load",
                "Flux administration could not refresh",
            ),
            cx,
        );
        let mut body: Vec<AnyElement> = status.into_iter().collect();
        if let Some(found) = query.data().filter(|_| ready) {
            if found.access.allowed {
                body.extend(
                    model::flux_sections(found, |at| {
                        self.exact_timestamp(at).unwrap_or_else(|| at.to_owned())
                    })
                    .iter()
                    .map(|section| self.admin_section(Provider::Flux, "", section, cx)),
                );
                let lines = model::provider_note(name, found.state)
                    .into_iter()
                    .chain(model::flux_notes(found))
                    .collect();
                body.extend(notes(name, lines));
                body.push(self.flux_export_view(cx));
            } else {
                body.push(denied(format!("gitops-admin-denied:{name}"), &found.access));
            }
        }
        (!body.is_empty()).then(|| panel(name, body))
    }

    fn admin_section(
        &self,
        provider: Provider,
        namespace: &str,
        section: &Section,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = format!("{}:{namespace}:{}", provider.label(), section.title);
        let last = section.rows.len().saturating_sub(1);
        let (create, form) = match provider {
            Provider::Argo => (
                self.admin_create_action(namespace, section.title, cx),
                self.admin_form(namespace, section.title, cx),
            ),
            Provider::Flux => (None, None),
        };
        let mut list = div()
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::border());
        for (index, row) in section.rows.iter().enumerate() {
            let id = format!("{key}:{index}");
            let actions = match provider {
                Provider::Argo => self.admin_row_actions(namespace, section.title, row, cx),
                Provider::Flux => Vec::new(),
            };
            list = list.child(inventory_row(&id, row, actions, index == last));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(ui::medium(ui::xs(section.title)))
                    .child(ui::muted(ui::xs(section.rows.len().to_string())))
                    .children(create.map(|create| div().ml_auto().child(create))),
            )
            .children(form)
            .children((!section.rows.is_empty()).then(|| {
                list.id(SharedString::from(format!("gitops-admin-rows:{key}")))
                    .test_support()
                    .role(Role::List)
                    .aria_label(section.title)
            }))
            .id(SharedString::from(format!("gitops-admin-section:{key}")))
            .test_support()
            .role(Role::Group)
            .aria_label(section.title)
            .into_any_element()
    }
}

/// Name, badges for what needs attention, then the quiet facts.
fn inventory_row(key: &str, row: &Row, actions: Vec<AnyElement>, last: bool) -> AnyElement {
    let mut badges: Vec<Div> = Vec::new();
    let mut facts: Vec<&str> = Vec::new();
    let mut messages: Vec<Div> = Vec::new();
    for part in &row.parts {
        match part {
            Part::Text(text) => facts.push(text),
            Part::State(tone, text) => badges.push(ui::status_badge(*tone, text.clone())),
            Part::Message(text) => {
                messages.push(ui::xs(text.clone()).text_color(Tokens::destructive()));
            }
        }
    }
    let notes =
        row.notes.iter().enumerate().map(|(index, note)| {
            line(format!("gitops-admin-row-note:{key}:{index}"), note.clone())
        });
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .px(px(10.))
        .py(px(6.))
        .when(!last, |item| {
            item.border_b_1().border_color(Tokens::border())
        })
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .min_h(px(24.))
                        .gap_x(px(8.))
                        .gap_y(px(2.))
                        .child(ui::medium(ui::xs(row.name.clone())).min_w_0())
                        .children(badges)
                        .child(ui::muted(ui::xs(facts.join(" · "))).min_w_0()),
                )
                .children(messages.into_iter().map(|message| message.min_w_0()))
                .children(notes),
        )
        .when(!actions.is_empty(), |item| {
            item.child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(4.))
                    .children(actions),
            )
        })
        .id(SharedString::from(format!("gitops-admin-row:{key}")))
        .test_support()
        .role(Role::ListItem)
        .aria_label(row.label())
        .into_any_element()
}
