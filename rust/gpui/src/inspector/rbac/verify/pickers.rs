//! Access reviews use the inspection context, never a union of the workspace's API groups.
use super::{IdentityKind, IdentitySource, Inspector, Verifier};
use crate::inspector::controls::metadata;
use gpui_kit::component::input::InputState;
use gpui_kit::{App, Context, Div, Entity, Window};
use kubecove_lib::commands::builtin_kinds::BUILTIN_KINDS;
use kubecove_lib::models::{DiscoveredResourceKind, ResourceSummary};
use std::collections::{BTreeMap, HashMap};

fn resource_key(group: &str, plural: &str) -> String {
    if group.is_empty() {
        plural.to_owned()
    } else {
        format!("{plural}.{group}")
    }
}

fn discovered(view: &Inspector) -> &[DiscoveredResourceKind] {
    if view.observation.contexts().first() == Some(&view.scope.context) {
        &view.live.catalog[..view.live.primary_catalog_len]
    } else {
        &[]
    }
}

fn row_group(row: &ResourceSummary) -> Option<&str> {
    let group = metadata::group(row);
    if let Some(version) = &row.api_version
        && version.split_once('/').map_or("", |(group, _)| group) != group
    {
        return None;
    }
    Some(group)
}

fn resources(view: &Inspector) -> BTreeMap<String, bool> {
    // list_resource_kinds only discovers CRDs. The typed catalog also covers
    // cluster-scoped targets outside the current namespace's loaded rows.
    let mut resources = BTreeMap::new();
    for kind in BUILTIN_KINDS.iter().filter(|kind| kind.table) {
        resources.insert(resource_key(kind.group, kind.plural), kind.namespaced);
    }
    if view.settings.integrations.scope_reread {
        return resources;
    }
    for kind in discovered(view) {
        resources.insert(resource_key(&kind.group, &kind.plural), kind.namespaced);
    }
    for row in view.target_rows(&view.scope.context) {
        if let (Some(plural), Some(group)) = (&row.plural, row_group(row)) {
            resources
                .entry(resource_key(group, plural))
                .or_insert(row.namespaced.unwrap_or(row.namespace.is_some()));
        }
    }
    resources
}

fn resource_names(view: &Inspector, namespace: &str, group: &str, plural: &str) -> Vec<String> {
    let builtin = BUILTIN_KINDS
        .iter()
        .find(|kind| kind.table && kind.group == group && kind.plural == plural)
        .map(|kind| (kind.kind, kind.api_version()));
    let mut by_kind = HashMap::new();
    if let Some((kind, version)) = &builtin {
        by_kind.insert((*kind, version.as_str()), plural);
    }
    for kind in discovered(view).iter().filter(|kind| kind.group == group) {
        by_kind.insert(
            (kind.kind.as_str(), kind.api_version.as_str()),
            kind.plural.as_str(),
        );
    }
    let mut names: Vec<_> = view
        .target_rows(&view.scope.context)
        .filter(|row| {
            if row.namespace.as_deref().unwrap_or_default() != namespace
                || row_group(row) != Some(group)
            {
                return false;
            }
            row.plural.as_deref().or_else(|| {
                let version = row.api_version.as_deref()?;
                by_kind.get(&(row.kind.as_str(), version)).copied()
            }) == Some(plural)
        })
        .map(|row| row.name.clone())
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

#[derive(Clone, Copy)]
pub(super) enum Picker {
    IdentityNamespace,
    Resource,
    Namespace,
    Name,
}

impl Picker {
    fn options(self, view: &Inspector, cx: &App) -> Vec<String> {
        let Some(data) = view.rbac.data() else {
            return vec![];
        };
        if data.cluster != view.scope.context {
            return vec![];
        }
        match self {
            Self::IdentityNamespace | Self::Namespace => {
                let mut names = if view.settings.integrations.scope_reread {
                    Default::default()
                } else {
                    view.target_namespaces(&data.cluster)
                };
                for item in &data.namespace_access {
                    if item.cluster == data.cluster {
                        names.insert(item.namespace.clone());
                    }
                }
                names.into_iter().collect()
            }
            Self::Resource => resources(view).into_keys().collect(),
            Self::Name if view.settings.integrations.scope_reread => vec![],
            Self::Name => {
                let verifier = &view.rbac.verifier;
                resource_names(
                    view,
                    verifier.target_namespace.read(cx).value().trim(),
                    verifier.api_group.read(cx).value().trim(),
                    verifier.resource.read(cx).value().trim(),
                )
            }
        }
    }

    fn input(self, verifier: &Verifier) -> &Entity<InputState> {
        match self {
            Self::IdentityNamespace => &verifier.namespace,
            Self::Resource => &verifier.resource,
            Self::Namespace => &verifier.target_namespace,
            Self::Name => &verifier.resource_name,
        }
    }

    pub(super) fn field(self, verifier: &Verifier, cx: &mut Context<Inspector>) -> Div {
        let (id, label) = match self {
            Self::IdentityNamespace => ("rbac-identity-namespace", "ServiceAccount namespace"),
            Self::Resource => ("rbac-resource", "Resource"),
            Self::Namespace => ("rbac-namespace", "Namespace, blank for cluster"),
            Self::Name => ("rbac-resource-name", "Resource name, optional"),
        };
        metadata::field(
            self.input(verifier),
            id,
            label,
            move |view, cx| self.options(view, cx),
            move |view, key, window, cx| {
                if matches!(self, Self::IdentityNamespace) {
                    view.rbac.identity = IdentitySource::Manual;
                }
                let cluster_scoped =
                    matches!(self, Self::Resource) && resources(view).get(key) == Some(&false);
                let verifier = &mut view.rbac.verifier;
                let mut set = |input: &Entity<InputState>, value: &str| {
                    if input.read(cx).value().as_str() != value {
                        input.update(cx, |input, cx| {
                            input.set_value(value.to_owned(), window, cx)
                        });
                        verifier.clear_dependents(input, window, cx);
                    }
                };
                if matches!(self, Self::Resource) {
                    let (plural, group) = key.split_once('.').unwrap_or((key, ""));
                    set(&verifier.resource, plural);
                    set(&verifier.api_group, group);
                    if cluster_scoped {
                        set(&verifier.target_namespace, "");
                    }
                } else {
                    set(self.input(verifier), key);
                }
                verifier.reset();
            },
            cx,
        )
    }
}

impl Verifier {
    pub(super) fn clear_dependents(
        &self,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Inspector>,
    ) {
        let resource = input == &self.resource || input == &self.api_group;
        if resource {
            self.subresource
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        if resource || input == &self.target_namespace {
            self.resource_name
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    pub(in crate::inspector::rbac) fn reset_target(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Inspector>,
    ) {
        self.reset();
        self.manual_kind = IdentityKind::User;
        self.non_resource = false;
        for (input, value) in [
            (&self.name, ""),
            (&self.namespace, "default"),
            (&self.groups, "system:authenticated"),
            (&self.verb, "get"),
            (&self.resource, "pods"),
            (&self.api_group, ""),
            (&self.target_namespace, ""),
            (&self.subresource, ""),
            (&self.resource_name, ""),
            (&self.url, "/healthz"),
        ] {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }
}
