//! Visible labels are shorter than the full names exposed to assistive technology.
use super::super::detail::Detail;
use super::{Hit, Inspector, PaletteState, actions::Action};

pub(super) struct Row {
    pub title: String,
    pub icon: &'static str,
    pub meta: String,
}

pub(super) struct Preview {
    pub description: String,
    pub fields: Vec<(&'static str, String)>,
    pub open: &'static str,
}

fn icon(name: &str) -> &'static str {
    match name {
        "Settings" | "Back to app" => "settings",
        "Open Workspaces" => "panels-top-left",
        "Workspace Overview" => "table-2",
        "Cluster Overview" | "Network" => "network",
        "Workloads" => "boxes",
        "Deployment" => "rocket",
        "StatefulSet" | "ReplicaSet" | "DaemonSet" | "HorizontalPodAutoscaler" => "layers",
        "Job" | "CronJob" => "clock",
        "Service" | "Ingress" | "NetworkPolicy" | "Port Forwards" => "waypoints",
        "Node" => "server",
        "StorageClass" | "Storage" => "hard-drive",
        "PersistentVolume" | "PersistentVolumeClaim" => "database",
        "Secret" => "lock-keyhole",
        "PodDisruptionBudget" => "shield",
        "ResourceQuota" => "sliders-horizontal",
        "Config" | "ConfigMap" => "file-cog",
        "GitOps" => "git-branch",
        "Incidents" => "activity",
        "RBAC" => "shield",
        "Helm" | "Releases" => "package",
        _ => "box",
    }
}

impl PaletteState {
    pub(super) fn hit_id(&self, hit: Hit) -> String {
        match hit {
            Hit::Resource(index) => {
                let row = &self.resources[index];
                format!(
                    "palette-resource:{}:{}:{}:{}:{}",
                    row.cluster,
                    row.api_version.as_deref().unwrap_or_default(),
                    row.kind,
                    row.namespace.as_deref().unwrap_or_default(),
                    row.name
                )
            }
            Hit::Namespace(index) => format!("palette-namespace:{}", self.namespace_hits[index]),
            Hit::Header(index) | Hit::Nav(index) => format!("palette-entry:{}", self.nav[index].id),
            Hit::Command(index) => self.commands[index].id.clone(),
            Hit::View(index) => format!("palette-view:{}", self.view_hits[index].0.id),
        }
    }

    pub(super) fn hit_label(&self, hit: Hit) -> &str {
        match hit {
            Hit::Resource(index) => &self.resources[index].name,
            Hit::Namespace(index) => &self.namespace_hits[index],
            Hit::Header(index) | Hit::Nav(index) => &self.nav[index].label,
            Hit::Command(index) => &self.commands[index].label,
            Hit::View(index) => &self.view_hits[index].1,
        }
    }
}

impl Inspector {
    pub(super) fn palette_row(&self, hit: Hit) -> Row {
        let state = &self.palette;
        let label = state.hit_label(hit);
        let context = &self.scope.context;
        let (title, icon, meta) = match hit {
            Hit::Resource(index) => {
                let row = &state.resources[index];
                let meta = match row.namespace.as_deref().filter(|ns| !ns.is_empty()) {
                    Some(ns) => format!("{} / {ns} / {}", row.cluster, row.kind),
                    None => format!("{} / {}", row.cluster, row.kind),
                };
                (label, icon(&row.kind), meta)
            }
            Hit::Namespace(_) => (label, "folder", context.clone()),
            Hit::View(index) => (
                state.view_hits[index].0.name.as_str(),
                "bookmark",
                "Named view".to_owned(),
            ),
            Hit::Nav(_) | Hit::Header(_) => {
                let (parent, title) = label.split_once(" › ").unwrap_or(("", label));
                (title, icon(title), parent.to_owned())
            }
            Hit::Command(index) => match &state.commands[index].action {
                Action::Context(name) => ("Switch context", "arrow-right-left", name.clone()),
                Action::CompareContexts => (label, "git-compare-arrows", String::new()),
                Action::SaveView | Action::ManageViews => (label, "bookmark", String::new()),
                action => {
                    let (title, icon) = match action {
                        Action::Logs => ("Open logs", "file-code-corner"),
                        Action::Scale => ("Scale", "sliders-horizontal"),
                        _ => ("Restart", "rotate-ccw"),
                    };
                    let mut meta = String::new();
                    if let Detail::Ready(detail) = &self.detail {
                        let row = &detail.data.summary;
                        let ns = row.namespace.as_deref().unwrap_or_default();
                        if &row.cluster != context {
                            meta = format!("{} / ", row.cluster);
                        }
                        meta.push_str(ns);
                        meta.push('/');
                        meta.push_str(&row.name);
                    }
                    (title, icon, meta)
                }
            },
        };
        Row {
            title: title.to_owned(),
            icon,
            meta,
        }
    }

    pub(super) fn palette_preview(&self, hit: Hit) -> Preview {
        let state = &self.palette;
        let label = state.hit_label(hit);
        let context = &self.scope.context;
        let mut fields = Vec::new();
        let mut open = "Open";
        let description = match hit {
            Hit::Resource(index) => {
                let row = &state.resources[index];
                fields.push(("Kind", row.kind.clone()));
                fields.push(("Context", row.cluster.clone()));
                if let Some(ns) = &row.namespace {
                    fields.push(("Namespace", ns.clone()));
                }
                if let Some(api) = &row.api_version {
                    fields.push(("API version", api.clone()));
                }
                open = "Inspect resource";
                format!("Inspect this {} in the active workspace.", row.kind)
            }
            Hit::Namespace(_) => {
                fields.push(("Context", context.clone()));
                open = "Open namespace";
                "Browse resources in this namespace.".into()
            }
            Hit::View(index) => {
                fields.push(("Scope", state.view_hits[index].0.question.summary()));
                open = "Open view";
                "Open this saved view. It reads the cluster again.".into()
            }
            Hit::Nav(_) => {
                fields.push(("Context", context.clone()));
                if let Some((section, kind)) = label.split_once(" › ") {
                    fields.push(("Section", section.to_owned()));
                    format!("Browse {kind} in {section}.")
                } else {
                    format!("Open the {label} view.")
                }
            }
            Hit::Header(_) => {
                fields.push(("Context", context.clone()));
                match label {
                    "Open Workspaces" => "Choose a saved workspace or open a new one.",
                    "Settings" => "Change appearance and workspace preferences.",
                    _ => "Return to the active workspace.",
                }
                .into()
            }
            Hit::Command(index) => match &state.commands[index].action {
                Action::Context(name) => {
                    open = "Switch context";
                    fields.push(("From", context.clone()));
                    fields.push(("To", name.clone()));
                    "Change the active cluster for this workspace.".into()
                }
                Action::SaveView => "Save the resource browser's search, filters and scope.".into(),
                Action::ManageViews => "Open, rename or delete saved views.".into(),
                Action::CompareContexts => {
                    fields.push(("Contexts", self.workspace_contexts().join(", ")));
                    "Compare resources across workspace contexts.".into()
                }
                action => {
                    if let Detail::Ready(detail) = &self.detail {
                        let row = &detail.data.summary;
                        fields.push(("Context", row.cluster.clone()));
                        fields.push(("Namespace", row.namespace.clone().unwrap_or_default()));
                        fields.push(("Kind", row.kind.clone()));
                        fields.push(("Name", row.name.clone()));
                    }
                    if matches!(action, Action::Logs) {
                        open = "Open logs";
                        "Read logs for the selected resource.".into()
                    } else {
                        open = "Open actions";
                        "Open the Actions tab to review this change.".into()
                    }
                }
            },
        };
        Preview {
            description,
            fields,
            open,
        }
    }
}
