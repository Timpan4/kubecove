//! Sign-in and notification settings of one instance. Their `ConfigMaps` can hold secrets by
//! mistake, so only types, names and counts leave this file.
use crate::commands::admin::lists::outcome;
use crate::commands::helpers::{YamlBudget, check_yaml};
use crate::models::{
    AppError, ArgoNotifications, ArgoSignIn, GitOpsConfigurationState, GitOpsReadGap,
};
use k8s_openapi::api::core::v1::ConfigMap;
use kube::Client;
use kube::api::Api;
use serde_yaml::Value;
use std::collections::{BTreeMap, BTreeSet};

type Settings = BTreeMap<String, String>;

pub(super) async fn read(
    client: &Client,
    namespace: &str,
    gaps: &mut Vec<GitOpsReadGap>,
) -> Result<(ArgoSignIn, ArgoNotifications), AppError> {
    let general = settings(client, namespace, "argocd-cm", gaps).await?;
    let roles = settings(client, namespace, "argocd-rbac-cm", gaps).await?;
    let notifications = settings(client, namespace, "argocd-notifications-cm", gaps).await?;
    Ok((
        sign_in(general.as_ref(), roles.as_ref()),
        notifications_from(notifications.as_ref()),
    ))
}

/// `None` when it could not be read. A missing `ConfigMap` has no settings.
async fn settings(
    client: &Client,
    namespace: &str,
    name: &str,
    gaps: &mut Vec<GitOpsReadGap>,
) -> Result<Option<Settings>, AppError> {
    let api: Api<ConfigMap> = Api::namespaced(client.clone(), namespace);
    match api.get_opt(name).await.map_err(AppError::from) {
        Ok(found) => Ok(Some(found.and_then(|map| map.data).unwrap_or_default())),
        Err(error) => {
            gaps.push(GitOpsReadGap {
                permission: format!("get configmaps/{name}"),
                namespace: Some(namespace.to_owned()),
                outcome: outcome(error)?,
            });
            Ok(None)
        }
    }
}

fn sign_in(general: Option<&Settings>, roles: Option<&Settings>) -> ArgoSignIn {
    let default_role = roles
        .and_then(|roles| roles.get("policy.default"))
        .map(|role| role.trim().to_owned())
        .filter(|role| !role.is_empty());
    let Some(general) = general else {
        return ArgoSignIn {
            state: GitOpsConfigurationState::Unreadable,
            types: Vec::new(),
            admin_enabled: None,
            default_role,
        };
    };
    let set = |key: &str| {
        general
            .get(key)
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
    };
    let mut types = Vec::new();
    if set("oidc.config").is_some() {
        types.push("OIDC".to_owned());
    }
    if let Some(dex) = set("dex.config") {
        types.extend(connectors(dex));
    }
    ArgoSignIn {
        state: state(!types.is_empty()),
        types,
        admin_enabled: Some(set("admin.enabled") != Some("false")),
        default_role,
    }
}

fn state(configured: bool) -> GitOpsConfigurationState {
    if configured {
        GitOpsConfigurationState::Configured
    } else {
        GitOpsConfigurationState::NotConfigured
    }
}

/// The connector types of a Dex configuration. One that cannot be parsed is still configured.
fn connectors(dex: &str) -> Vec<String> {
    // Aliases can make a small text expand to gigabytes.
    if check_yaml(dex, &mut YamlBudget::default()).is_err() {
        return vec!["Dex".to_owned()];
    }
    let Ok(config) = serde_yaml::from_str::<Value>(dex) else {
        return vec!["Dex".to_owned()];
    };
    let types: BTreeSet<String> = config
        .get("connectors")
        .and_then(Value::as_sequence)
        .into_iter()
        .flatten()
        .filter_map(|connector| connector.get("type")?.as_str())
        .map(|kind| format!("Dex: {kind}"))
        .collect();
    types.into_iter().collect()
}

fn notifications_from(settings: Option<&Settings>) -> ArgoNotifications {
    let named = |prefix: &str| -> Vec<String> {
        settings
            .into_iter()
            .flat_map(BTreeMap::keys)
            .filter_map(|key| key.strip_prefix(prefix))
            .map(str::to_owned)
            .collect()
    };
    let services = named("service.");
    ArgoNotifications {
        state: if settings.is_none() {
            GitOpsConfigurationState::Unreadable
        } else {
            state(!services.is_empty())
        },
        services,
        triggers: named("trigger."),
        templates: named("template.").len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(values: &[(&str, &str)]) -> Settings {
        values
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    // Failure mode: a client secret written into the ConfigMap reaches the client.
    #[test]
    fn only_types_leave_the_sign_in_settings() {
        let general = settings(&[
            (
                "oidc.config",
                "issuer: https://id.example\nclientSecret: hunter2",
            ),
            (
                "dex.config",
                "connectors:\n- type: github\n  id: gh\n  config:\n    clientSecret: hunter2\n",
            ),
            ("admin.enabled", "false"),
        ]);
        let roles = settings(&[("policy.default", "role:readonly")]);
        let sign_in = sign_in(Some(&general), Some(&roles));
        assert_eq!(sign_in.types, ["OIDC", "Dex: github"]);
        assert_eq!(sign_in.admin_enabled, Some(false));
        assert_eq!(sign_in.default_role.as_deref(), Some("role:readonly"));
        assert!(!serde_json::to_string(&sign_in).unwrap().contains("hunter2"));
        assert_eq!(connectors("connectors: [unclosed"), ["Dex"]);
    }

    // Failure mode: a denied read is shown as a missing configuration.
    #[test]
    fn unreadable_settings_are_not_missing_ones() {
        let unread = sign_in(None, None);
        assert_eq!(unread.state, GitOpsConfigurationState::Unreadable);
        assert_eq!(unread.admin_enabled, None);
        assert_eq!(
            notifications_from(None).state,
            GitOpsConfigurationState::Unreadable
        );
        let empty = Settings::new();
        assert_eq!(
            sign_in(Some(&empty), None).state,
            GitOpsConfigurationState::NotConfigured
        );
        let slack = settings(&[("service.slack", "token: hunter2"), ("template.a", "x")]);
        let found = notifications_from(Some(&slack));
        assert_eq!(found.services, ["slack"]);
        assert_eq!((found.triggers.len(), found.templates), (0, 1));
    }
}
