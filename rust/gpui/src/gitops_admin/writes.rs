//! The changes to Argo CD administration. Each one is only previewed here. The shared Plan dialog
//! shows the review and confirms it.
//!
//! No field takes a credential: a form picks the Secret that holds it by name.

#[path = "writes/credential.rs"]
mod credential;
#[path = "writes/form.rs"]
mod form;
#[path = "writes/request.rs"]
mod request;

use super::super::Inspector;
use super::super::controls::{Variant, button};
use super::model::{DESTINATIONS, PROJECTS, REPOSITORIES, Row, object_label};
use crate::backend::Backend;
use crate::targets::TestSupportExt;
use form::Form;
use gpui_kit::{AnyElement, Context, Role, SharedString, Window, prelude::*};
use kubecove_lib::models::{
    ArgoAdminProject, GitOpsAdminChange, GitOpsAdminRequest, GitOpsAdminTarget,
};
use std::rc::Rc;

#[derive(Default)]
pub(super) struct Writes {
    form: Option<Form>,
}

/// What an open form changes.
#[derive(Clone)]
enum Action {
    RegisterRepository,
    RegisterDestination,
    CreateProject,
    EditProject(Box<ArgoAdminProject>, GitOpsAdminTarget),
    RotateRepository(GitOpsAdminTarget),
    RotateDestination(GitOpsAdminTarget),
}

impl Inspector {
    /// The button that adds a row to one section of an Argo CD instance.
    pub(super) fn admin_create_action(
        &self,
        namespace: &str,
        section: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (label, action) = match section {
            REPOSITORIES => ("Register repository", Action::RegisterRepository),
            DESTINATIONS => ("Register destination", Action::RegisterDestination),
            PROJECTS => ("Create project", Action::CreateProject),
            _ => return None,
        };
        let namespace = namespace.to_owned();
        Some(
            button(Variant::Outline, 24., false)
                .child(label)
                .id(SharedString::from(format!(
                    "gitops-admin-create:{namespace}:{label}"
                )))
                .test_support()
                .role(Role::Button)
                .aria_label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    let (namespace, action) = (namespace.clone(), action.clone());
                    this.open_admin_form(namespace, section, action, label.into(), window, cx);
                }))
                .into_any_element(),
        )
    }

    /// The changes one row offers. A row without a live object offers none.
    pub(super) fn admin_row_actions(
        &self,
        namespace: &str,
        section: &'static str,
        row: &Row,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(target) = row.object.as_ref().and_then(|object| {
            Some(GitOpsAdminTarget {
                name: object.name.clone(),
                uid: object.uid.clone()?,
            })
        }) else {
            return Vec::new();
        };
        let (edit, text, removal) = match section {
            REPOSITORIES => (
                Some(Action::RotateRepository(target.clone())),
                "Rotate credential",
                GitOpsAdminChange::RemoveRepository {
                    target: target.clone(),
                },
            ),
            DESTINATIONS => (
                Some(Action::RotateDestination(target.clone())),
                "Rotate credential",
                GitOpsAdminChange::RemoveDestination {
                    target: target.clone(),
                },
            ),
            PROJECTS => (
                self.admin_project(namespace, &target)
                    .map(|project| Action::EditProject(Box::new(project.clone()), target.clone())),
                "Edit",
                GitOpsAdminChange::RemoveProject {
                    target: target.clone(),
                },
            ),
            _ => return Vec::new(),
        };
        let key = format!("{namespace}:{section}:{}", target.uid);
        let edit = edit.map(|action| {
            let label = format!("{text} {}", row.name);
            let (namespace, heading) = (namespace.to_owned(), label.clone());
            button(Variant::Ghost, 24., false)
                .child(text)
                .id(SharedString::from(format!("gitops-admin-edit:{key}")))
                .test_support()
                .role(Role::Button)
                .aria_label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    let (namespace, action) = (namespace.clone(), action.clone());
                    this.open_admin_form(namespace, section, action, heading.clone(), window, cx);
                }))
                .into_any_element()
        });
        let namespace = namespace.to_owned();
        let remove = button(Variant::Ghost, 24., false)
            .child("Remove")
            .id(SharedString::from(format!("gitops-admin-remove:{key}")))
            .test_support()
            .role(Role::Button)
            .aria_label(format!("Remove {}", row.name))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.review_admin_change(namespace.clone(), removal.clone(), window, cx);
            }))
            .into_any_element();
        edit.into_iter().chain([remove]).collect()
    }

    fn admin_project(
        &self,
        namespace: &str,
        target: &GitOpsAdminTarget,
    ) -> Option<&ArgoAdminProject> {
        self.gitops_admin
            .argo
            .data()?
            .instances
            .iter()
            .find(|instance| instance.namespace == namespace)?
            .projects
            .iter()
            .find(|project| project.object.uid.as_ref() == Some(&target.uid))
    }

    /// The controller that manages a registration. Rust then blocks every change to it.
    fn admin_owner(&self, namespace: &str, target: &GitOpsAdminTarget) -> Option<String> {
        let found = self.gitops_admin.argo.data()?;
        let instance = found
            .instances
            .iter()
            .find(|instance| instance.namespace == namespace)?;
        let repositories = instance.repositories.iter();
        let destinations = instance.destinations.iter();
        repositories
            .map(|entry| (&entry.object, &entry.managed_by))
            .chain(destinations.map(|entry| (&entry.object, &entry.managed_by)))
            .find(|(object, _)| {
                object
                    .as_ref()
                    .is_some_and(|object| object.uid.as_ref() == Some(&target.uid))
            })
            .and_then(|(_, owner)| owner.as_ref())
            .map(object_label)
    }

    /// Opens the shared Plan review. The preview only reads, and it runs again for a new review.
    fn review_admin_change(
        &mut self,
        namespace: String,
        change: GitOpsAdminChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((context, _)) = self.gitops_admin.scope.clone() else {
            return;
        };
        let request = GitOpsAdminRequest {
            cluster_context: context,
            namespace,
            change,
            kubeconfig_env_var: None,
        };
        self.open_plan_from(
            "administration change",
            // One object is changed, so the failure policy has nothing to decide.
            Rc::new(move |backend: &dyn Backend, _| {
                backend.preview_gitops_administration(request.clone())
            }),
            window,
            cx,
        );
    }
}
