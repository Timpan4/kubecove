//! The credential of a change: a Secret picked by name. Its value never reaches a client.

use super::super::super::request::Query;
use super::super::super::{Inspector, friendly_error::Operation};
use super::super::line;
use super::super::model::DESTINATIONS;
use super::Action;
use super::form::field;
use crate::backend::Scope;
use gpui_kit::component::select::{SearchableVec, Select, SelectState};
use gpui_kit::{Context, Div, Entity, SharedString, Window, prelude::*, px};
use kubecove_lib::models::{WatchResourceKey, WatchResourceKind};

type Picker = Entity<SelectState<SearchableVec<SharedString>>>;

/// The choice of a public repository. No Secret can have this name.
pub(super) const NO_CREDENTIAL: &str = "No credential";

pub(super) struct Credential {
    pub required: bool,
    pub picker: Picker,
    /// Names and UIDs of the Secrets in the instance's namespace.
    pub secrets: Query<Vec<(SharedString, String)>>,
}

impl Credential {
    pub(super) fn new(required: bool, window: &mut Window, cx: &mut Context<Inspector>) -> Self {
        let first: Vec<_> = (!required)
            .then(|| SharedString::from(NO_CREDENTIAL))
            .into_iter()
            .collect();
        let picker = cx.new(|cx| {
            let mut picker =
                SelectState::new(SearchableVec::new(first), None, window, cx).searchable(true);
            if !required {
                picker.set_selected_value(&NO_CREDENTIAL.into(), window, cx);
            }
            picker
        });
        Self {
            required,
            picker,
            secrets: Query::default(),
        }
    }
}

impl Inspector {
    /// Lists the Secrets of the instance's namespace for their names and UIDs. The rows hold no
    /// values.
    pub(super) fn read_admin_secrets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((context, _)) = self.gitops_admin.scope.clone() else {
            return;
        };
        let backend = self.backend.clone();
        let Some(form) = &mut self.gitops_admin.writes.form else {
            return;
        };
        let namespace = form.namespace.clone();
        // A credential cannot replace itself.
        let own = match &form.action {
            Action::RotateRepository(target) | Action::RotateDestination(target) => {
                Some(target.uid.clone())
            }
            _ => None,
        };
        let Some(credential) = &mut form.credential else {
            return;
        };
        let (picker, required) = (credential.picker.clone(), credential.required);
        let read = backend.kind_resources(
            Scope {
                context,
                namespaces: vec![namespace.clone()],
            },
            WatchResourceKey {
                resource_kind: WatchResourceKind {
                    kind: "Secret".into(),
                    group: None,
                    version: None,
                    api_version: None,
                    plural: None,
                    namespaced: Some(true),
                },
                namespace: Some(namespace.clone()),
            },
        );
        // The form owns this read, so closing it or opening another one drops the answer.
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = read.await.map(|found| {
                let mut secrets: Vec<_> = found
                    .rows
                    .iter()
                    .filter(|row| row.namespace.as_deref() == Some(namespace.as_str()))
                    .filter(|row| row.uid != own)
                    .filter_map(|row| {
                        Some((SharedString::from(row.name.clone()), row.uid.clone()?))
                    })
                    .collect();
                secrets.sort();
                secrets
            });
            let _ = this.update_in(cx, |this, window, cx| {
                if let Ok(secrets) = &result {
                    let names: Vec<_> = (!required)
                        .then(|| SharedString::from(NO_CREDENTIAL))
                        .into_iter()
                        .chain(secrets.iter().map(|(name, _)| name.clone()))
                        .collect();
                    picker.update(cx, |picker, cx| {
                        picker.set_items(SearchableVec::new(names), window, cx);
                    });
                }
                if let Some(form) = &mut this.gitops_admin.writes.form
                    && let Some(credential) = &mut form.credential
                {
                    credential.secrets.settle(result);
                }
                cx.notify();
            });
        });
        credential.secrets.start(task);
    }

    pub(super) fn credential_field(
        &self,
        namespace: &str,
        section: &str,
        credential: &Credential,
        cx: &mut Context<Self>,
    ) -> Div {
        let secrets = &credential.secrets;
        let label = "Credential Secret";
        let placeholder = match secrets.data() {
            None if secrets.fetching() => "Reading Secrets".to_owned(),
            Some(found) if found.is_empty() => format!("No Secret found in {namespace}"),
            _ => "Choose a Secret".to_owned(),
        };
        let failure = secrets.failure().map(|error| {
            self.partial_read_failure(
                "Secret names could not load",
                error,
                Operation::Resources,
                cx,
            )
        });
        let keys = if section == DESTINATIONS {
            "It needs the key config with an Argo CD cluster configuration."
        } else {
            "It needs the keys that Argo CD reads, such as username and password, or sshPrivateKey."
        };
        field(
            label,
            Select::new(&credential.picker)
                .id("gitops-admin-secret")
                .accessibility_label(label)
                .placeholder(placeholder)
                .disabled(credential.required && secrets.data().is_none_or(Vec::is_empty))
                .h(px(28.))
                .text_xs(),
        )
        .children(failure)
        .child(line(
            "gitops-admin-secret-note",
            format!("KubeCove never asks for a credential. It reads this Secret when you confirm, and never shows its values. {keys}"),
        ))
    }
}
