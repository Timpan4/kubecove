use super::{Inspector, Page};
use crate::targets::TestSupportExt;
use crate::{theme::Tokens, ui, workspaces::shortcuts::Target};
use gpui_kit::{Context, SharedString, div, prelude::*, px};

impl Inspector {
    pub(super) fn saved_shortcuts(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shortcuts = &self.saved_overview.shortcuts;
        div()
            .id("overview-shortcuts")
            .test_support()
            .aria_description(shortcuts.len().to_string())
            .flex()
            .flex_wrap()
            .items_start()
            .min_h(px(64.))
            .p(px(12.))
            .gap(px(8.))
            .when(shortcuts.is_empty(), |view| {
                view.child(ui::sm("No shortcuts"))
            })
            .children(shortcuts.iter().map(|shortcut| {
                let target = shortcut.target.clone();
                let icon = match &target {
                    Target::Argo { .. } => "git-branch",
                    Target::Namespace { .. } => "layers",
                    Target::Compare { .. } => "git-compare-arrows",
                    Target::Resources { .. } => "boxes",
                };
                ui::outline_button()
                    .id(SharedString::from(format!("shortcut:{}", shortcut.id)))
                    .test_support()
                    .aria_label(shortcut.label.clone())
                    .h(px(24.))
                    .pl(px(6.))
                    .pr(px(8.))
                    .child(ui::icon(icon, 12., Tokens::foreground()))
                    .child(ui::medium(ui::text(shortcut.label.clone(), 12., 19.5)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let target = target.clone();
                        this.navigate_or_defer(window, cx, move |this, window, cx| {
                            this.open_saved_shortcut(&target, window, cx);
                        });
                    }))
            }))
    }

    fn open_saved_shortcut(
        &mut self,
        target: &Target,
        window: &mut gpui_kit::Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            Target::Argo { argo_app } => match argo_app {
                Some(name) => {
                    let context = self
                        .effective_context()
                        .unwrap_or_else(|| self.scope.context.clone());
                    self.visit_scope(
                        crate::workspaces::entries::EntryKind::App,
                        context,
                        None,
                        name.clone(),
                        cx,
                    );
                    // A shortcut names an Application of the context GitOps reads.
                    self.open_gitops_application(
                        super::gitops_page::ApplicationTarget {
                            context: self.scope.context.clone(),
                            namespace: None,
                            name: name.clone(),
                        },
                        cx,
                    );
                }
                None => self.open_page(Page::GitOps, cx),
            },
            Target::Resources { namespace }
            | Target::Namespace { namespace }
            | Target::Compare { namespace, .. } => {
                self.select_namespace(namespace.clone(), window, cx);
                self.shortcut_owner = self.launcher.active.and_then(|id| {
                    let scope = &self.launcher.transfer.documents.get(&id)?["spec"]["scope"];
                    let filter = scope["gitOpsFilter"]
                        .as_str()
                        .or_else(|| scope["argoAppFilter"].as_str())?;
                    (!filter.is_empty())
                        .then(|| (id, self.scope.context.clone(), filter.to_owned()))
                });
                self.filter(cx);
            }
        }
    }
    pub(super) fn shortcut_owner_matches(
        &self,
        row: &kubecove_lib::models::ResourceSummary,
    ) -> bool {
        let Some((workspace, context, filter)) = &self.shortcut_owner else {
            return true;
        };
        if self.launcher.active != Some(*workspace) || self.scope.context != *context {
            return true;
        }
        if let Some(owner) = &row.git_ops_owner {
            if owner.provider == "argo" && owner.kind == "Application" && owner.name == *filter {
                return true;
            }
            if !matches!(
                (owner.provider.as_str(), owner.kind.as_str()),
                ("argo", "Application") | ("flux", "Kustomization" | "HelmRelease")
            ) {
                return false;
            }
            return filter.split(':').eq([
                owner.provider.as_str(),
                owner.kind.as_str(),
                owner.namespace.as_deref().unwrap_or_default(),
                owner.name.as_str(),
            ]);
        }
        row.argo_app.as_deref().is_some_and(|app| {
            app == filter || filter.split(':').eq(["argo", "Application", "", app])
        })
    }
}
