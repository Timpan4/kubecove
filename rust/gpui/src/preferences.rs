//! Native persistence types mirror the browser's partializeSettings contract.
mod store;
mod tauri_migration;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
pub use store::Store;
pub(crate) use tauri_migration::parse_web_workspace;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimestampTimezone {
    #[default]
    Local,
    Utc,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum YamlShape {
    #[default]
    Kubectl,
    ApplyClean,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum YamlFormat {
    #[default]
    Yaml,
    Kyaml,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffStyle {
    #[default]
    Clean,
    Git,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LogLayout {
    #[default]
    Stacked,
    Gutter,
    OneLine,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResourceGrouping {
    Owner,
    #[default]
    OwnerKind,
    Flat,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryMode {
    #[default]
    Cards,
    List,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Preferences {
    pub show_exact_timestamps: bool,
    pub show_usage_footer: bool,
    pub measure_working_set: bool,
    pub expand_timeline_by_default: bool,
    pub resource_grouping: ResourceGrouping,
    pub show_ownership_map_by_default: bool,
    pub show_full_topology_on_selection: bool,
    #[serde(rename = "showUnavailableGitOpsProviders")]
    pub show_unavailable_git_ops_providers: bool,
    pub skip_change_review: bool,
    pub redact_secrets: bool,
    pub show_custom_resources: bool,
    pub debug_mode_enabled: bool,
    pub auto_start_saved_port_forwards: bool,
    pub keep_live_sessions_on_workspace_switch: bool,
    pub allow_yaml_force_conflicts: bool,
    pub yaml_error_lens_enabled: bool,
    #[serde(rename = "gitOpsViewMode")]
    pub git_ops_view_mode: DeliveryMode,
    pub helm_view_mode: DeliveryMode,
    pub timestamp_timezone: TimestampTimezone,
    pub yaml_view_mode_default: YamlShape,
    pub yaml_encoding_default: YamlFormat,
    pub yaml_diff_style: DiffStyle,
    pub log_layout: LogLayout,
    pub resource_kind_lanes: KindLanes,
    pub argo_profiles: Vec<ArgoProfile>,
    pub argo_connection_preferences: BTreeMap<String, ConnectionPreference>,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            show_exact_timestamps: false,
            show_usage_footer: false,
            measure_working_set: false,
            expand_timeline_by_default: false,
            resource_grouping: ResourceGrouping::default(),
            show_ownership_map_by_default: true,
            show_full_topology_on_selection: false,
            show_unavailable_git_ops_providers: false,
            skip_change_review: false,
            redact_secrets: true,
            show_custom_resources: true,
            debug_mode_enabled: false,
            auto_start_saved_port_forwards: false,
            keep_live_sessions_on_workspace_switch: false,
            allow_yaml_force_conflicts: false,
            yaml_error_lens_enabled: true,
            git_ops_view_mode: DeliveryMode::default(),
            helm_view_mode: DeliveryMode::default(),
            timestamp_timezone: TimestampTimezone::default(),
            yaml_view_mode_default: YamlShape::default(),
            yaml_encoding_default: YamlFormat::default(),
            yaml_diff_style: DiffStyle::default(),
            log_layout: LogLayout::default(),
            resource_kind_lanes: KindLanes::default(),
            argo_profiles: Vec::new(),
            argo_connection_preferences: BTreeMap::new(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArgoProfile {
    pub id: String,
    pub endpoint: Endpoint,
    pub cluster_context: Option<String>,
    pub workspace_id: Option<String>,
    pub kubeconfig_source_key: Option<String>,
    pub remember_credential: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Endpoint {
    ExternalHttps {
        url: String,
    },
    ServiceTunnel {
        namespace: String,
        service_name: String,
        service_port: u16,
        scheme: String,
        root_path: Option<String>,
        tls_server_name: Option<String>,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ConnectionPreference {
    Automatic,
    Kubernetes,
    Connected { profile_id: String },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KindLanes {
    pub first: Vec<String>,
    pub normal: Vec<String>,
    pub last: Vec<String>,
}
impl Default for KindLanes {
    fn default() -> Self {
        let strings = |items: &[&str]| items.iter().map(|s| (*s).to_owned()).collect();
        Self {
            first: strings(&["Pod", "Deployment", "StatefulSet", "DaemonSet"]),
            normal: strings(&[
                "CronJob",
                "Job",
                "Service",
                "Ingress",
                "NetworkPolicy",
                "ConfigMap",
                "Secret",
                "PersistentVolumeClaim",
                "HorizontalPodAutoscaler",
                "PodDisruptionBudget",
                "ResourceQuota",
                "*",
            ]),
            last: strings(&["ReplicaSet", "Node", "PersistentVolume", "StorageClass"]),
        }
    }
}
impl KindLanes {
    pub fn order(&self, kind: &str) -> usize {
        let mut fallback = None;
        let mut count = 0;
        for (index, candidate) in self
            .first
            .iter()
            .chain(&self.normal)
            .chain(&self.last)
            .enumerate()
        {
            if candidate == kind {
                return index;
            }
            if candidate == "*" {
                fallback = Some(index);
            }
            count = index + 1;
        }
        fallback.unwrap_or(count)
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Updates {
    pub last_checked_at: Option<String>,
    pub dismissed_version: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedForward {
    pub request: kubecove_lib::models::PortForwardRequest,
    pub label: String,
}
/// Groups and filters the Fleet page. It selects no target and authorizes nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct ContextLabels {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Document {
    pub version: u32,
    pub revision: u64,
    pub preferences: Preferences,
    pub updates: Updates,
    pub workspaces: Vec<crate::workspaces::SavedWorkspace>,
    pub workspace_documents: BTreeMap<u64, serde_json::Value>,
    pub workspace_entry_points: BTreeMap<u64, crate::workspaces::entries::Entries>,
    pub saved_forward_presets: std::collections::HashMap<String, Vec<SavedForward>>,
    /// Named views by workspace id, kept as stored so an entry from another
    /// version survives a save. `workspaces::named_views` reads them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub named_views: BTreeMap<u64, Vec<serde_json::Value>>,
    /// The environment and team the user assigned to a context, by context name (ADR 0055).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub context_labels: BTreeMap<String, ContextLabels>,
    /// IDs of the bundled resource profiles that are off.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub disabled_profiles: BTreeSet<String>,
    /// `exportedAt` of the Tauri snapshot this document imported. Import runs once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tauri_migration_imported: Option<String>,
    /// What the Tauri import skipped or kept, shown in Settings until dismissed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tauri_migration_notice: Option<String>,
}
impl Document {
    pub fn forget_workspaces(&mut self) {
        self.workspaces.clear();
        self.workspace_documents.clear();
        self.workspace_entry_points.clear();
        self.named_views.clear();
        self.saved_forward_presets.clear();
    }

    /// Keeps a workspace's port forwards when it is renamed, because they are filed under its
    /// name. Another workspace that still has the old name keeps them too.
    pub fn move_forward_presets(&mut self, id: u64, from: &str, to: &str) {
        let shared = self
            .workspaces
            .iter()
            .any(|saved| saved.id != id && saved.name == from);
        let keys = self
            .saved_forward_presets
            .keys()
            .filter_map(|key| {
                let (source, context, name) =
                    serde_json::from_str::<(Option<String>, String, String)>(key).ok()?;
                let moved = serde_json::to_string(&(source, context, to)).ok()?;
                (name == from).then(|| (key.clone(), moved))
            })
            .collect::<Vec<_>>();
        for (key, moved) in keys {
            let forwards = if shared {
                self.saved_forward_presets.get(&key).cloned()
            } else {
                self.saved_forward_presets.remove(&key)
            };
            let kept = self.saved_forward_presets.entry(moved).or_default();
            for forward in forwards.unwrap_or_default() {
                if !kept.iter().any(|known| {
                    serde_json::to_value(known).ok() == serde_json::to_value(&forward).ok()
                }) {
                    kept.push(forward);
                }
            }
        }
    }
}
impl Default for Document {
    fn default() -> Self {
        Self {
            version: 2,
            revision: 0,
            preferences: Preferences::default(),
            updates: Updates::default(),
            workspaces: Vec::new(),
            workspace_documents: BTreeMap::new(),
            workspace_entry_points: BTreeMap::new(),
            saved_forward_presets: std::collections::HashMap::new(),
            named_views: BTreeMap::new(),
            context_labels: BTreeMap::new(),
            disabled_profiles: BTreeSet::new(),
            tauri_migration_imported: None,
            tauri_migration_notice: None,
        }
    }
}
