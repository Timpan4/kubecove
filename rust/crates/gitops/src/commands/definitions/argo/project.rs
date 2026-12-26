//! What an `AppProject` allows, by the rules of Argo CD's `AppProject.IsSourcePermitted`,
//! `IsDestinationPermitted` and `IsGroupKindPermitted`.
use crate::commands::delivery::argo::glob;
use crate::commands::delivery::argo::report::{items, text};
use crate::commands::delivery::argo::source::{Source, repository};
use serde_json::Value;

pub(super) const IN_CLUSTER: &str = "https://kubernetes.default.svc";

/// The destination of an Application spec, with both names of the local cluster filled in.
pub(super) struct Destination<'a> {
    pub(super) server: Option<&'a str>,
    pub(super) name: Option<&'a str>,
    pub(super) namespace: &'a str,
}

impl<'a> Destination<'a> {
    pub(super) fn of(spec: &'a Value) -> Self {
        let mut server = text(spec, "/destination/server");
        let mut name = text(spec, "/destination/name");
        if name == Some("in-cluster") {
            server.get_or_insert(IN_CLUSTER);
        }
        if server == Some(IN_CLUSTER) {
            name.get_or_insert("in-cluster");
        }
        Self {
            server,
            name,
            namespace: text(spec, "/destination/namespace").unwrap_or_default(),
        }
    }

    pub(super) fn local(&self) -> bool {
        self.server == Some(IN_CLUSTER)
    }

    /// Such as `in-cluster / tenant-a`.
    pub(super) fn label(&self) -> String {
        let cluster = self
            .name
            .map(str::to_owned)
            .or_else(|| self.server.map(repository))
            .unwrap_or_else(|| "unknown cluster".into());
        if self.namespace.is_empty() {
            cluster
        } else {
            format!("{cluster} / {}", self.namespace)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    Allowed,
    Denied(String),
    /// The project names the cluster in the other form, which only Argo CD can map.
    Unknown(String),
}

/// `!` in front of a pattern denies.
fn negated(pattern: &str) -> Option<&str> {
    pattern.strip_prefix('!')
}

fn matches(pattern: &str, value: &str) -> bool {
    pattern == "*" || glob::matches(pattern, value)
}

/// Repositories match with `/` as a separator, so one `*` stays inside a segment. `None` when a
/// pattern also uses `**` or alternatives and only Argo CD can tell.
fn repository_matches(pattern: &str, url: &str) -> Option<bool> {
    if pattern == "*" {
        return Some(true);
    }
    let (pattern, url) = (normalized(pattern), normalized(url));
    if pattern.contains("**") || pattern.contains('{') {
        // Without separators a pattern matches at least as much.
        let single = pattern.replace("**", "").contains(['*', '?', '[']);
        return match glob::matches(&pattern, &url) {
            true if single => None,
            matched => Some(matched),
        };
    }
    let (patterns, parts): (Vec<_>, Vec<_>) =
        (pattern.split('/').collect(), url.split('/').collect());
    Some(
        patterns.len() == parts.len()
            && patterns
                .iter()
                .zip(parts)
                .all(|(pattern, part)| glob::matches(pattern, part)),
    )
}

/// `git.NormalizeGitURL`: `git@host:path` and `ssh://git@host/path` are the same repository.
fn normalized(url: &str) -> String {
    let url = url.trim().to_lowercase();
    let url = url.strip_suffix(".git").unwrap_or(&url);
    match url.strip_prefix("ssh://") {
        Some(url) => url.to_owned(),
        None if !url.contains("://") && url.contains('@') => url.replacen(':', "/", 1),
        None => url.to_owned(),
    }
}

fn strings<'a>(value: &'a Value, pointer: &str) -> Vec<&'a str> {
    items(value, pointer)
        .iter()
        .filter_map(Value::as_str)
        .collect()
}

/// Whether the project takes Applications from this namespace.
pub(super) fn serves(project: &Value, namespace: &str) -> bool {
    text(project, "/metadata/namespace") == Some(namespace)
        || strings(project, "/spec/sourceNamespaces")
            .iter()
            .any(|pattern| matches(pattern, namespace))
}

/// The first rule of `project` that the Application breaks. `namespace` is the Application's own.
pub(super) fn permits(project: &Value, app_spec: &Value, namespace: &str) -> Verdict {
    let name = text(project, "/metadata/name").unwrap_or_default();
    if !serves(project, namespace) {
        return Verdict::Denied(format!(
            "AppProject {name} does not allow Applications in the namespace {namespace}."
        ));
    }
    let mut open = None;
    for source in Source::all(app_spec) {
        let repo = repository(source.repo());
        match permits_repository(project, source.repo()) {
            Some(true) => {}
            Some(false) => {
                return Verdict::Denied(format!(
                    "AppProject {name} does not allow the repository {repo}."
                ));
            }
            None => {
                open = Some(format!(
                    "Only Argo CD can check the repository {repo} against AppProject {name}."
                ));
            }
        }
    }
    let destination = destination(project, name, &Destination::of(app_spec));
    match (destination, open) {
        (Verdict::Allowed, Some(open)) => Verdict::Unknown(open),
        (verdict, _) => verdict,
    }
}

/// A denied pattern that does not match the repository allows it, also without another entry.
fn permits_repository(project: &Value, repo: &str) -> Option<bool> {
    let mut allowed = false;
    let (mut can_allow, mut can_deny) = (false, false);
    for pattern in strings(project, "/spec/sourceRepos") {
        match (negated(pattern), negated(pattern).unwrap_or(pattern)) {
            (Some(_), pattern) => match repository_matches(pattern, repo) {
                Some(true) => return Some(false),
                Some(false) => allowed = true,
                None => can_deny = true,
            },
            (None, pattern) => match repository_matches(pattern, repo) {
                Some(matched) => allowed |= matched,
                None => can_allow = true,
            },
        }
    }
    (!can_deny && (allowed || !can_allow)).then_some(allowed)
}

/// `isDestinationMatched`, where a part of the destination that only Argo CD can look up is open.
fn destination(project: &Value, name: &str, wanted: &Destination<'_>) -> Verdict {
    let rule = |pattern: &str, value: &str| match negated(pattern) {
        Some(pattern) => !glob::matches(pattern, value),
        None => matches(pattern, value),
    };
    let denies = |pattern: &str| negated(pattern).is_some();
    let refused = || {
        Verdict::Denied(format!(
            "AppProject {name} does not allow the destination {}.",
            wanted.label()
        ))
    };
    let mut allowed = false;
    let (mut can_allow, mut can_deny) = (false, false);
    for item in items(project, "/spec/destinations") {
        let (server, cluster, namespace) = (
            text(item, "/server").unwrap_or_default(),
            text(item, "/name").unwrap_or_default(),
            text(item, "/namespace").unwrap_or_default(),
        );
        // `None` when the entry uses the form of the cluster that the Application leaves out.
        let known = |pattern: &str, value: Option<&str>| match value {
            Some(value) => Some(rule(pattern, value)),
            None if pattern.is_empty() => Some(false),
            None => None,
        };
        let by_server = known(server, wanted.server);
        let by_name = known(cluster, wanted.name);
        let by_namespace = rule(namespace, wanted.namespace);
        if by_namespace && (by_server == Some(true) || by_name == Some(true)) {
            allowed = true;
        } else if by_name == Some(false) && denies(cluster)
            || by_server == Some(false) && denies(server) && by_namespace
            || !by_namespace && denies(namespace) && by_server == Some(true)
        {
            return refused();
        } else if by_server.is_none() && denies(server) || by_name.is_none() && denies(cluster) {
            can_deny = true;
        } else if by_namespace && (by_server.is_none() || by_name.is_none()) {
            can_allow = true;
        }
    }
    let own_clusters_only =
        project.pointer("/spec/permitOnlyProjectScopedClusters") == Some(&Value::Bool(true));
    if can_deny || can_allow && !allowed || allowed && own_clusters_only {
        Verdict::Unknown(format!(
            "Only Argo CD can check the destination {} against AppProject {name}.",
            wanted.label()
        ))
    } else if allowed {
        Verdict::Allowed
    } else {
        refused()
    }
}

/// Whether the project allows an object. A cluster-scoped one needs an entry in the whitelist.
pub(super) fn permits_object(
    project: &Value,
    group: &str,
    kind: &str,
    name: &str,
    namespaced: bool,
) -> bool {
    let listed = |pointer: &str| {
        items(project, pointer).iter().any(|item| {
            matches(text(item, "/kind").unwrap_or_default(), kind)
                && matches(text(item, "/group").unwrap_or_default(), group)
                && (namespaced || text(item, "/name").is_none_or(|pattern| matches(pattern, name)))
        })
    };
    if namespaced {
        let open = project
            .pointer("/spec/namespaceResourceWhitelist")
            .is_none_or(Value::is_null);
        (open || listed("/spec/namespaceResourceWhitelist"))
            && !listed("/spec/namespaceResourceBlacklist")
    } else {
        listed("/spec/clusterResourceWhitelist") && !listed("/spec/clusterResourceBlacklist")
    }
}

#[cfg(test)]
mod tests {
    use super::{Verdict, permits, permits_object};
    use serde_json::{Value, json};

    fn verdict(repos: &[&str], destinations: Value, repo: &str, destination: Value) -> Verdict {
        let project = json!({
            "metadata": { "name": "tenants", "namespace": "argocd" },
            "spec": { "sourceRepos": repos, "destinations": destinations },
        });
        let spec =
            json!({ "source": { "repoURL": repo, "path": "." }, "destination": destination });
        permits(&project, &spec, "argocd")
    }

    #[test]
    fn repositories_follow_the_rules_of_argo_cd() {
        let anywhere = || json!([{ "server": "*", "namespace": "*" }]);
        let here = || json!({ "name": "in-cluster", "namespace": "a" });
        let cases: [(&[&str], &str, Option<bool>); 9] = [
            (&["*"], "https://git.example.com/org/app", Some(true)),
            (&[], "https://git.example.com/org/app", Some(false)),
            (
                &["https://git.example.com/org/*"],
                "https://git.example.com/org/app.git",
                Some(true),
            ),
            // One star stays inside a segment.
            (
                &["https://git.example.com/*"],
                "https://git.example.com/org/app",
                Some(false),
            ),
            (
                &["https://git.example.com/**"],
                "https://git.example.com/org/app",
                Some(true),
            ),
            (
                &["https://git.example.com/**/app-*"],
                "https://git.example.com/org/app-a",
                None,
            ),
            (
                &["git@git.example.com:org/*"],
                "ssh://git@git.example.com/org/app",
                Some(true),
            ),
            (
                &["*", "!https://git.example.com/org/*"],
                "https://git.example.com/org/app",
                Some(false),
            ),
            // A denied pattern alone allows everything else.
            (
                &["!https://git.example.com/org/*"],
                "https://other.example.com/app",
                Some(true),
            ),
        ];
        for (repos, repo, allowed) in cases {
            let found = verdict(repos, anywhere(), repo, here());
            let expected = match allowed {
                Some(true) => matches!(found, Verdict::Allowed),
                Some(false) => matches!(found, Verdict::Denied(_)),
                None => matches!(found, Verdict::Unknown(_)),
            };
            assert!(expected, "{repos:?} {repo}: {found:?}");
        }
    }

    #[test]
    fn destinations_follow_the_rules_of_argo_cd() {
        let here = "https://kubernetes.default.svc";
        for (rules, destination, allowed) in [
            (
                json!([{ "name": "in-cluster", "namespace": "a" }]),
                json!({ "server": here, "namespace": "a" }),
                Some(true),
            ),
            (
                json!([{ "server": here, "namespace": "a" }]),
                json!({ "server": here, "namespace": "b" }),
                Some(false),
            ),
            (
                json!([{ "server": here, "namespace": "*" }, { "server": here, "namespace": "!kube-*" }]),
                json!({ "server": here, "namespace": "kube-system" }),
                Some(false),
            ),
            (
                json!([{ "server": here, "namespace": "!kube-*" }]),
                json!({ "server": here, "namespace": "a" }),
                Some(true),
            ),
            // A denied cluster name counts in every namespace.
            (
                json!([{ "server": "*", "namespace": "*" }, { "name": "!in-cluster", "namespace": "x" }]),
                json!({ "server": here, "namespace": "a" }),
                Some(false),
            ),
            // Only Argo CD knows the address behind another name.
            (
                json!([{ "server": "https://prod.example.com", "namespace": "*" }]),
                json!({ "name": "prod", "namespace": "a" }),
                None,
            ),
        ] {
            let found = verdict(
                &["*"],
                rules.clone(),
                "https://git.example.com/a",
                destination,
            );
            let expected = match allowed {
                Some(true) => matches!(found, Verdict::Allowed),
                Some(false) => matches!(found, Verdict::Denied(_)),
                None => matches!(found, Verdict::Unknown(_)),
            };
            assert!(expected, "{rules}: {found:?}");
        }
    }

    #[test]
    fn cluster_scoped_kinds_are_denied_until_they_are_listed() {
        let project = |spec: Value| json!({ "spec": spec });
        let role = |spec: Value, name: &str| {
            permits_object(
                &project(spec),
                "rbac.authorization.k8s.io",
                "ClusterRole",
                name,
                false,
            )
        };
        assert!(!role(json!({}), "a"));
        let listed = json!({ "clusterResourceWhitelist": [{ "group": "*", "kind": "ClusterRole", "name": "team-*" }] });
        assert!(role(listed.clone(), "team-a"));
        assert!(!role(listed, "admin"));
        let config = |spec: Value| permits_object(&project(spec), "", "ConfigMap", "a", true);
        assert!(config(json!({})));
        assert!(!config(json!({ "namespaceResourceWhitelist": [] })));
        assert!(!config(
            json!({ "namespaceResourceBlacklist": [{ "group": "", "kind": "ConfigMap" }] })
        ));
    }
}
