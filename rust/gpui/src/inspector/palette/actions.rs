//! Commands enter the same tabs and context picker as the workspace controls.
//! Only the Actions tab's own buttons can request a review or change a draft.

use super::super::detail::{self, Detail, DetailTab};
use super::Inspector;
use crate::actions::{self, RowId};
use crate::workspaces::named_views::NamedView;
use gpui_kit::component::select::{SearchableVec, SelectEvent};
use gpui_kit::{Context, SharedString, Window};

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Action {
    Context(String),
    CompareContexts,
    Logs,
    Restart,
    Scale,
    SaveView,
    ManageViews,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Command {
    pub id: String,
    pub label: String,
    pub(super) action: Action,
    source: u64,
}

impl Inspector {
    /// The saved views whose name matches `query`, each with its accessible
    /// name. A view with exactly that name is first.
    pub(super) fn palette_views(&self, query: &str) -> Vec<(NamedView, String)> {
        let term = query.trim().to_lowercase();
        let (mut views, _) = self.named_view_list();
        views.sort_by_key(|view| !view.is_named(query));
        views
            .into_iter()
            .filter(|view| view.name.to_lowercase().contains(&term))
            .map(|view| {
                let label = format!("Named view {}", view.name);
                (view, label)
            })
            .collect()
    }

    pub(super) fn palette_commands(&self, query: &str) -> Vec<Command> {
        let term = query.trim().to_lowercase();
        let source = self.launcher.kubeconfig.generation();
        let mut commands = self.workspace_commands(query);
        for (id, label, action) in [
            ("save", "Save current view", Action::SaveView),
            ("manage", "Manage named views", Action::ManageViews),
        ] {
            if label.to_lowercase().contains(&term) {
                commands.push(Command {
                    id: format!("palette-named-views:{id}"),
                    label: label.into(),
                    action,
                    source,
                });
            }
        }
        commands
    }

    fn workspace_commands(&self, query: &str) -> Vec<Command> {
        let term = query.trim().to_lowercase();
        let source = self.launcher.kubeconfig.generation();
        let mut commands = Vec::new();
        if let Detail::Ready(detail) = &self.detail {
            let resource = &detail.data.summary;
            let (version, group) = match resource.kind.as_str() {
                "Pod" | "Service" => ("v1", "core"),
                _ => ("apps/v1", "apps"),
            };
            if let Some(namespace) = resource.namespace.as_deref().filter(|ns| !ns.is_empty())
                && !resource.name.is_empty()
                && !resource.cluster.is_empty()
                && self.workspace_contexts().contains(&resource.cluster)
                && resource.dynamic != Some(true)
                && resource
                    .group
                    .as_deref()
                    .is_none_or(|api| api.is_empty() || api == group)
                && resource
                    .api_version
                    .as_deref()
                    .is_none_or(|api| api == version)
            {
                let mut add = |title: &str, action| {
                    let label = format!(
                        "{title} · {} {namespace}/{} · {}",
                        resource.kind, resource.name, resource.cluster
                    );
                    if label.to_lowercase().contains(&term) {
                        commands.push(Command {
                            id: format!(
                                "palette-action:{title}:{}",
                                crate::incidents::resource_key(resource)
                            ),
                            label,
                            action,
                            source,
                        });
                    }
                };
                if detail::available(DetailTab::Logs, resource) {
                    add("Open logs", Action::Logs);
                }
                let rows = actions::rows(resource);
                if rows.iter().any(|row| row.id == RowId::Restart) {
                    add("Restart", Action::Restart);
                }
                if rows.iter().any(|row| row.id == RowId::Replicas) {
                    add("Scale", Action::Scale);
                }
            }
        }
        if "compare contexts".contains(&term) && self.has_multiple_workspace_contexts() {
            commands.push(Command {
                id: "palette-compare-contexts".into(),
                label: "Compare contexts".into(),
                action: Action::CompareContexts,
                source,
            });
        }
        if self.launcher.contexts.loading() || self.launcher.contexts.failure().is_some() {
            return commands;
        }
        let current = self.effective_context();
        let limit = commands.len() + 8;
        for (name, _) in &self.launcher.context_choices {
            if name.is_empty() || current.as_ref() == Some(name) {
                continue;
            }
            if format!("switch context {}", name.to_lowercase()).contains(&term) {
                commands.push(Command {
                    id: format!("palette-context:{name}"),
                    label: format!("Switch context · {name}"),
                    action: Action::Context(name.clone()),
                    source,
                });
                if commands.len() == limit {
                    break;
                }
            }
        }
        commands
    }

    pub(super) fn run_palette_command(
        &mut self,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command.action {
            Action::SaveView | Action::ManageViews => self.show_named_views(window, cx),
            Action::CompareContexts => self.open_page(super::Page::Overview, cx),
            Action::Context(name) => {
                // Use the header subscription, including its rollback on refused navigation.
                let context = SharedString::from(name);
                self.context_picker.update(cx, |picker, cx| {
                    picker.set_selected_value(&context, window, cx);
                    if picker.selected_value() == Some(&context) {
                        cx.emit(SelectEvent::<SearchableVec<SharedString>>::Confirm(Some(
                            context,
                        )));
                    }
                });
            }
            Action::Logs => self.set_tab(DetailTab::Logs, window, cx),
            action @ (Action::Restart | Action::Scale) => {
                self.set_tab(DetailTab::Actions, window, cx);
                if let Some(actions) = self.actions_state() {
                    let filter = if action == Action::Scale {
                        "scale"
                    } else {
                        "restart"
                    };
                    actions.filter_to(filter, window, cx);
                }
            }
        }
    }
}
