//! Access reviews use the inspection context, never a union of the workspace's API groups.
use super::{IdentityKind, IdentitySource, Inspector, Verifier};
use crate::inspector::controls::metadata;
use gpui_kit::component::input::InputState;
use gpui_kit::{App, Context, Div, Entity, Window};
use std::collections::BTreeMap;

fn resource_key(group: &str, plural: &str) -> String {
    if group.is_empty() {
        plural.to_owned()
    } else {
        format!("{plural}.{group}")
    }
}

fn resources(view: &Inspector) -> BTreeMap<String, bool> {
    let mut resources = BTreeMap::new();
    if view.observation.contexts().first() == Some(&view.scope.context) {
        for kind in view.live.catalog.iter().take(view.live.primary_catalog_len) {
            resources.insert(resource_key(&kind.group, &kind.plural), kind.namespaced);
        }
    }
    for row in view.target_rows(&view.scope.context) {
        if let Some(plural) = &row.plural {
            resources.insert(
                resource_key(metadata::group(row), plural),
                row.namespaced.unwrap_or(row.namespace.is_some()),
            );
        }
    }
    resources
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
                let mut names = view.target_namespaces(&data.cluster);
                for item in &data.namespace_access {
                    if item.cluster == data.cluster {
                        names.insert(item.namespace.clone());
                    }
                }
                names.into_iter().collect()
            }
            Self::Resource => resources(view).into_keys().collect(),
            Self::Name => {
                let verifier = &view.rbac.verifier;
                let plural = verifier.resource.read(cx).value();
                let group = verifier.api_group.read(cx).value();
                let namespace = verifier.target_namespace.read(cx).value();
                let mut names: Vec<_> = view
                    .target_rows(&data.cluster)
                    .filter(|row| {
                        row.namespace.as_deref().unwrap_or_default() == namespace.trim()
                            && row.plural.as_deref() == Some(plural.trim())
                            && metadata::group(row) == group.trim()
                    })
                    .map(|row| row.name.clone())
                    .collect();
                names.sort_unstable();
                names.dedup();
                names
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
