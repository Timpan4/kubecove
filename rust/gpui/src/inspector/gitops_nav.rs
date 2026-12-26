//! The sidebar's GitOps and Helm sections: `buildGitOpsNode` and the Helm
//! node in `workspaceShellModel.ts`, drawn like `SidebarTreeNode.svelte` with
//! the visuals of `resourceVisuals.ts`. Only the chevron expands a node, and
//! providers show once detected, as with `showUnavailableGitOpsProviders` off.

use super::sidebar_fold::{self, Fold, Folded};
use super::sidebar_tree::ROW_HEIGHT;
use super::{Inspector, Page};
use crate::gitops_surface::{ARGO_KINDS, FLUX_FAMILIES, Focus};
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{
    AnyElement, ClickEvent, Context, FontWeight, Hsla, SharedString, div, prelude::*, px,
};

/// What clicking a row opens.
#[derive(Clone, Copy)]
enum Open {
    GitOps(Focus),
    Helm,
    Nothing,
}

/// One tree row: depth, ids, label, visual, expansion and target.
struct Row {
    depth: usize,
    id: String,
    /// The node a chevron toggles, when it has children.
    toggle: Option<&'static str>,
    label: &'static str,
    icon: &'static str,
    tone: fn() -> Hsla,
    open: Open,
    disabled: bool,
    /// The height the row shows, which a folding parent cuts.
    shown: f32,
    /// Whether a folding parent keeps the row from taking clicks.
    inert: bool,
}

fn row(
    depth: usize,
    id: String,
    toggle: Option<&'static str>,
    label: &'static str,
    (icon, tone): (&'static str, fn() -> Hsla),
    open: Open,
) -> Row {
    Row {
        depth,
        id,
        toggle,
        label,
        icon,
        tone,
        open,
        disabled: false,
        shown: ROW_HEIGHT,
        inert: false,
    }
}

impl Folded for Row {
    fn shown(&mut self) -> &mut f32 {
        &mut self.shown
    }

    fn make_inert(&mut self) {
        self.inert = true;
    }
}

/// The fold of the node `node`. Flux families share labels with the built-in
/// branches, so the key names the section.
fn fold_key(node: &str) -> String {
    format!("gitops:{node}")
}

/// `getResourceKindVisual` for the GitOps kinds.
fn kind_visual(label: &str) -> (&'static str, fn() -> Hsla) {
    match label {
        "Argo CD Applications" => ("git-branch", Tokens::primary),
        "Argo CD ApplicationSets" => ("workflow", Tokens::primary),
        "Argo CD AppProjects" => ("shield", Tokens::primary),
        "Flux Git Repositories" => ("git-branch", Tokens::muted_foreground),
        "Flux Buckets" => ("database", Tokens::storage),
        "Flux Kustomizations" => ("layers", Tokens::workload),
        "Flux Providers" => ("network", Tokens::network),
        "Flux Alerts" => ("circle-alert", Tokens::cluster),
        "Flux Receivers" => ("cable", Tokens::network),
        "Flux Image Policies" | "Flux Image Update Automations" => {
            ("workflow", Tokens::muted_foreground)
        }
        _ => ("package", Tokens::muted_foreground),
    }
}

/// `getResourceGroupVisual` for the Flux families.
fn family_visual(label: &str) -> (&'static str, fn() -> Hsla) {
    match label {
        "Workloads" => ("boxes", Tokens::workload),
        "Notifications" => ("circle-alert", Tokens::cluster),
        "Image Automation" => ("workflow", Tokens::muted_foreground),
        _ => ("package", Tokens::muted_foreground),
    }
}

impl Inspector {
    /// The header location: the selected GitOps node's label.
    pub(super) fn gitops_location(&self) -> &'static str {
        match self.gitops_page.focus {
            Focus::Section => "GitOps",
            Focus::Deliveries => "All deliveries",
            Focus::Definitions => "Definitions",
            Focus::Administration => "Administration",
            Focus::Argo(None) => "Argo CD",
            Focus::Argo(Some(kind)) => ARGO_KINDS
                .iter()
                .find(|(item, _)| *item == kind)
                .map_or("Argo CD", |(_, label)| label),
            Focus::Flux {
                kind: Some(kind), ..
            } => FLUX_FAMILIES
                .iter()
                .flat_map(|(_, kinds)| kinds.iter())
                .find(|(item, _)| *item == kind)
                .map_or("Flux", |(_, label)| label),
            Focus::Flux {
                family: Some(family),
                ..
            } => family,
            Focus::Flux { .. } => "Flux",
        }
    }

    fn nav_open(&self, node: &str) -> bool {
        self.gitops_page.nav_open.contains(&node)
    }

    fn toggle_nav(&mut self, node: &'static str, cx: &mut Context<Self>) {
        let nodes = &mut self.gitops_page.nav_open;
        let open = match nodes.iter().position(|item| *item == node) {
            Some(index) => {
                nodes.remove(index);
                false
            }
            None => {
                nodes.push(node);
                true
            }
        };
        self.sidebar_tree.folds.start(&fold_key(node), open, cx);
        cx.notify();
    }

    /// How `node` shows its children this frame: `None` once it is closed and
    /// its fold has ended.
    fn nav_fold(&self, node: &str, cx: &mut Context<Self>) -> Option<Fold<'_>> {
        self.sidebar_tree
            .folds
            .branch(&fold_key(node), self.nav_open(node), cx)
    }

    fn delivery_rows(&self, cx: &mut Context<Self>) -> Vec<Row> {
        let mut rows = vec![row(
            0,
            "nav:GitOps".into(),
            Some("GitOps"),
            "GitOps",
            ("package", Tokens::muted_foreground),
            Open::GitOps(Focus::Section),
        )];
        if let Some(fold) = self.nav_fold("GitOps", cx) {
            rows.extend(fold.clip(self.provider_rows(cx)));
        }
        rows.push(row(
            0,
            "nav:Helm".into(),
            Some("Helm"),
            "Helm",
            ("package", Tokens::muted_foreground),
            Open::Helm,
        ));
        if let Some(fold) = self.nav_fold("Helm", cx) {
            let releases = row(
                1,
                "nav:Helm/Releases".into(),
                None,
                "Releases",
                ("package", Tokens::muted_foreground),
                Open::Helm,
            );
            rows.extend(fold.clip(vec![releases]));
        }
        rows
    }

    /// The rows under the GitOps node: the detected providers and their kinds.
    fn provider_rows(&self, cx: &mut Context<Self>) -> Vec<Row> {
        let detecting = self.loading.phase(
            "sidebar-gitops",
            self.gitops.inventory().is_none() && self.gitops.error().is_none(),
        );
        let unavailable = self
            .persisted
            .preferences
            .show_unavailable_git_ops_providers;
        let mut rows = Vec::new();
        match self.gitops.inventory() {
            Some(data) if detecting.ready() => {
                if data.argo.is_some() || unavailable {
                    rows.push(Row {
                        disabled: data.argo.is_none(),
                        ..row(
                            1,
                            "nav:Argo CD".into(),
                            Some("Argo CD"),
                            "Argo CD",
                            ("git-branch", Tokens::primary),
                            Open::GitOps(Focus::Argo(None)),
                        )
                    });
                    if data.argo.is_some()
                        && let Some(fold) = self.nav_fold("Argo CD", cx)
                    {
                        let kinds = ARGO_KINDS.iter().map(|(kind, label)| {
                            row(
                                2,
                                format!("nav:{label}"),
                                None,
                                label,
                                kind_visual(label),
                                Open::GitOps(Focus::Argo(Some(*kind))),
                            )
                        });
                        rows.extend(fold.clip(kinds.collect()));
                    }
                }
                if data.flux.is_some() || unavailable {
                    rows.push(Row {
                        disabled: data.flux.is_none(),
                        ..row(
                            1,
                            "nav:Flux".into(),
                            Some("Flux"),
                            "Flux",
                            ("package", Tokens::muted_foreground),
                            Open::GitOps(Focus::Flux {
                                family: None,
                                kind: None,
                            }),
                        )
                    });
                    if data.flux.is_some()
                        && let Some(fold) = self.nav_fold("Flux", cx)
                    {
                        rows.extend(fold.clip(self.flux_rows(cx)));
                    }
                }
            }
            _ if detecting.shown() => rows.push(Row {
                disabled: true,
                ..row(
                    1,
                    "nav:gitops-detecting".into(),
                    None,
                    "Detecting providers...",
                    ("package", Tokens::muted_foreground),
                    Open::Nothing,
                )
            }),
            _ => {}
        }
        // Other workspace contexts can have providers that the primary context lacks.
        rows.push(row(
            1,
            "nav:All deliveries".into(),
            None,
            "All deliveries",
            ("package", Tokens::muted_foreground),
            Open::GitOps(Focus::Deliveries),
        ));
        for (label, icon, focus) in [
            ("Definitions", "file-pen-line", Focus::Definitions),
            ("Administration", "wrench", Focus::Administration),
        ] {
            rows.push(row(
                1,
                format!("nav:{label}"),
                None,
                label,
                (icon, Tokens::primary),
                Open::GitOps(focus),
            ));
        }
        rows
    }

    /// The rows under the Flux node: its families and their kinds.
    fn flux_rows(&self, cx: &mut Context<Self>) -> Vec<Row> {
        let mut rows = Vec::new();
        for (family, kinds) in FLUX_FAMILIES {
            rows.push(row(
                2,
                format!("nav:Flux/{family}"),
                Some(family),
                family,
                family_visual(family),
                Open::GitOps(Focus::Flux {
                    family: Some(family),
                    kind: None,
                }),
            ));
            if let Some(fold) = self.nav_fold(family, cx) {
                let kinds = kinds.iter().map(|(kind, label)| {
                    row(
                        3,
                        format!("nav:{label}"),
                        None,
                        label,
                        kind_visual(label),
                        Open::GitOps(Focus::Flux {
                            family: None,
                            kind: Some(*kind),
                        }),
                    )
                });
                rows.extend(fold.clip(kinds.collect()));
            }
        }
        rows
    }

    fn nav_selected(&self, row: &Row) -> bool {
        match row.open {
            Open::GitOps(focus) => self.page == Page::GitOps && self.gitops_page.focus == focus,
            // The section row stands for the page; its one child selects the release list.
            // Installing a chart has no row of its own, so the section row stands for it.
            Open::Helm => {
                self.page == Page::Helm && (row.depth == 0) == self.helm_operations.installing()
            }
            Open::Nothing => false,
        }
    }

    /// The GitOps and Helm rows that open the Cluster section.
    pub(super) fn delivery_nav(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.delivery_rows(cx)
            .into_iter()
            .map(|row| {
                let selected = self.nav_selected(&row);
                let (visible, inert) = (row.shown, row.inert);
                let expanded = row.toggle.is_some_and(|node| self.nav_open(node));
                // The web `selectNode` returns for a disabled row, such as an unavailable provider.
                let open = if row.disabled {
                    Open::Nothing
                } else {
                    row.open
                };
                let toggle = row.toggle;
                let element = div()
                    .id(SharedString::from(row.id))
                    // A folding row takes no focus, as the web's sliding list is inert.
                    .map(|element| {
                        if inert {
                            element.pointer_target()
                        } else {
                            element.test_support()
                        }
                    })
                    .aria_selected(selected)
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .h(px(ROW_HEIGHT))
                    .pl(px(8. + 16. * row.depth as f32))
                    .pr(px(8.))
                    .text_color(if row.disabled {
                        Tokens::muted_foreground().opacity(0.7)
                    } else if selected {
                        Tokens::foreground()
                    } else {
                        Tokens::foreground().opacity(0.8)
                    })
                    // A disabled row keeps its background: `hover:bg-transparent`.
                    .map(|element| {
                        if row.disabled {
                            element.when(selected, |row| row.bg(Tokens::primary().opacity(0.1)))
                        } else {
                            element
                                .cursor_pointer()
                                .child(super::sidebar_tree::row_fill(selected))
                        }
                    })
                    .when(selected, |row| {
                        row.child(
                            div()
                                .absolute()
                                .left_0()
                                .top_0()
                                .bottom_0()
                                .w(px(2.))
                                .rounded_r(px(2.))
                                .bg(Tokens::primary()),
                        )
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("nav-toggle:{}", row.label)))
                            .pointer_target()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(18.))
                            .when_some(toggle, |chevron, node| {
                                chevron
                                    .child(crate::control_motion::eased(
                                        SharedString::from(format!("chevron:{}", row.label)),
                                        expanded,
                                        |open| ui::chevron(12., Tokens::muted_foreground(), open),
                                    ))
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_nav(node, cx);
                                    }))
                            }),
                    )
                    .child(
                        ui::icon(
                            row.icon,
                            if row.depth == 0 { 12. } else { 14. },
                            (row.tone)(),
                        )
                        .when(row.disabled, |icon| icon.opacity(0.7)),
                    )
                    .child(
                        ui::xs(row.label)
                            .line_height(px(12.))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(row.depth == 0, |text| text.font_weight(FontWeight::MEDIUM)),
                    )
                    // The chevron answers the pointer only; these keys fold for it.
                    .when_some(toggle, |element, node| {
                        element.on_key_down(cx.listener(
                            move |this, event: &gpui_kit::KeyDownEvent, _, cx| {
                                let open = match event.keystroke.key.as_str() {
                                    "right" => true,
                                    "left" => false,
                                    _ => return,
                                };
                                if this.nav_open(node) != open {
                                    this.toggle_nav(node, cx);
                                }
                                cx.stop_propagation();
                            },
                        ))
                    })
                    .when(!matches!(open, Open::Nothing), |element| {
                        element.on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| match open {
                                Open::GitOps(focus) => this.open_gitops(focus, cx),
                                Open::Helm => this.open_helm(cx),
                                Open::Nothing => {}
                            },
                        ))
                    });
                let element = element.into_any_element();
                let element = if inert {
                    sidebar_fold::inert(element)
                } else {
                    element
                };
                sidebar_fold::cut(element, ROW_HEIGHT, visible)
            })
            .collect()
    }
}
