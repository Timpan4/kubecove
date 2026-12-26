//! Compares observed bindings and roles with one operation, by the rules of the Kubernetes RBAC
//! authorizer.
use crate::models::{
    AccessBinding, AccessDifference, AccessEvidence, AccessField, AccessIdentity, AccessRole,
    AccessRule, DeliveryGap, DeliveryObjectRef, RbacAccessReviewOutcome, RbacAccessReviewResult,
    RbacAccessReviewTarget, RbacSubjectSummary,
};
use k8s_openapi::api::rbac::v1::{PolicyRule, RoleRef, Subject};
use kube::api::ObjectMeta;
use std::collections::{BTreeMap, BTreeSet};

const API_VERSION: &str = "rbac.authorization.k8s.io/v1";
const ALL: &str = "*";
/// A rule that misses more than this is unrelated, not nearly matching.
const NEAR: usize = 2;
const SHOWN_MATCHES: usize = 10;
const SHOWN_NEAR: usize = 5;
const SHOWN_ROLES: usize = 5;

pub(super) struct Bound {
    kind: &'static str,
    metadata: ObjectMeta,
    role: RoleRef,
    subjects: Vec<Subject>,
}

impl Bound {
    pub(super) fn new(
        kind: &'static str,
        metadata: ObjectMeta,
        role: RoleRef,
        subjects: Option<Vec<Subject>>,
    ) -> Self {
        Self {
            kind,
            metadata,
            role,
            subjects: subjects.unwrap_or_default(),
        }
    }
}

/// The namespace and the name.
type RoleKey = (Option<String>, String);
/// The UID and the rules.
type RoleEntry = (Option<String>, Vec<PolicyRule>);

/// Roles by namespace and name. A `ClusterRole` has no namespace.
pub(super) struct Roles {
    /// The namespace of the operation. Empty for a cluster-wide one.
    namespace: String,
    here_read: bool,
    elsewhere_read: bool,
    cluster_read: bool,
    by_name: BTreeMap<RoleKey, RoleEntry>,
}

impl Roles {
    /// Each flag says whether every role there was read.
    pub(super) fn new(
        namespace: String,
        here_read: bool,
        elsewhere_read: bool,
        cluster_read: bool,
    ) -> Self {
        Self {
            namespace,
            here_read,
            elsewhere_read,
            cluster_read,
            by_name: BTreeMap::new(),
        }
    }

    pub(super) fn add(&mut self, metadata: ObjectMeta, rules: Option<Vec<PolicyRule>>) {
        let key = (metadata.namespace, metadata.name.unwrap_or_default());
        self.by_name
            .insert(key, (metadata.uid, rules.unwrap_or_default()));
    }

    /// Whether a role that is not in the index is known not to exist.
    fn read(&self, namespace: Option<&str>) -> bool {
        match namespace {
            None => self.cluster_read,
            Some(namespace) if namespace == self.namespace => self.here_read,
            Some(_) => self.elsewhere_read,
        }
    }
}

pub(super) struct Inventory {
    pub(super) bindings: Vec<Bound>,
    /// Why some `RoleBindings` in the namespace of the operation are not in `bindings`.
    pub(super) namespace_gaps: Vec<DeliveryGap>,
    /// Why some `ClusterRoleBindings` are not in `bindings`.
    pub(super) cluster_gaps: Vec<DeliveryGap>,
    pub(super) roles: Roles,
}

impl Inventory {
    /// What is unknown about the bindings that could grant a role here. Only a `RoleBinding` in
    /// the namespace can grant a `Role`. A `ClusterRole` can also have a `ClusterRoleBinding`.
    fn binding_gaps(&self, cluster_role: bool) -> Vec<DeliveryGap> {
        let cluster = self.cluster_gaps.iter().filter(|_| cluster_role);
        self.namespace_gaps.iter().chain(cluster).cloned().collect()
    }
}

#[derive(Default)]
pub(super) struct Evidence {
    pub(super) bindings: Vec<AccessBinding>,
    pub(super) omitted_bindings: usize,
    pub(super) unbound_roles: Vec<AccessRole>,
    pub(super) omitted_roles: usize,
    matches: usize,
    near: usize,
}

pub(super) fn find(
    cluster: &str,
    inventory: &Inventory,
    identity: &AccessIdentity,
    target: &RbacAccessReviewTarget,
) -> Evidence {
    let mut found: Vec<AccessBinding> = inventory
        .bindings
        .iter()
        .filter_map(|bound| binding(cluster, bound, &inventory.roles, identity, target))
        .collect();
    found.sort_by_key(|item| {
        let rank = match item.evidence {
            AccessEvidence::Matches => 0,
            AccessEvidence::RoleUnreadable => 1,
            AccessEvidence::Nearly => 2,
            AccessEvidence::RoleMissing => 3,
        };
        let name = (item.binding.namespace.clone(), item.binding.name.clone());
        (rank, item.differences.len(), name)
    });
    let bound: BTreeSet<_> = found
        .iter()
        .filter(|item| item.evidence == AccessEvidence::Matches)
        .map(|item| (item.role.namespace.clone(), item.role.name.clone()))
        .collect();
    let matches = found
        .iter()
        .filter(|item| item.evidence == AccessEvidence::Matches)
        .count();
    let near = found
        .iter()
        .filter(|item| item.evidence == AccessEvidence::Nearly)
        .count();

    let (mut kept_matches, mut kept_others) = (0, 0);
    let all = found.len();
    found.retain(|item| {
        let (kept, limit) = if item.evidence == AccessEvidence::Matches {
            (&mut kept_matches, SHOWN_MATCHES)
        } else {
            (&mut kept_others, SHOWN_NEAR)
        };
        *kept += 1;
        *kept <= limit
    });
    let mut roles = unbound(cluster, inventory, &bound, target);
    let all_roles = roles.len();
    roles.truncate(SHOWN_ROLES);
    Evidence {
        omitted_bindings: all - found.len(),
        bindings: found,
        omitted_roles: all_roles - roles.len(),
        unbound_roles: roles,
        matches,
        near,
    }
}

/// `None` when the binding does not name the identity or grants something unrelated.
fn binding(
    cluster: &str,
    bound: &Bound,
    roles: &Roles,
    identity: &AccessIdentity,
    target: &RbacAccessReviewTarget,
) -> Option<AccessBinding> {
    let namespace = bound.metadata.namespace.as_deref();
    let subjects: Vec<RbacSubjectSummary> = bound
        .subjects
        .iter()
        .filter(|subject| names(subject, namespace, identity))
        .map(|subject| RbacSubjectSummary {
            kind: subject.kind.clone(),
            name: subject.name.clone(),
            namespace: subject.namespace.clone(),
        })
        .collect();
    if subjects.is_empty() {
        return None;
    }
    let role_namespace = namespace.filter(|_| bound.role.kind == "Role");
    let key = (role_namespace.map(str::to_string), bound.role.name.clone());
    let role = roles.by_name.get(&key);
    let scope = scope_difference(namespace, target);
    let nearest = role.and_then(|(_, rules)| nearest(rules, target));
    let (evidence, matched, differences) = match (role, nearest) {
        (Some(_), Some((closest, mut differences))) => {
            differences.extend(scope);
            if differences.len() > NEAR {
                return None;
            }
            let evidence = if differences.is_empty() {
                AccessEvidence::Matches
            } else {
                AccessEvidence::Nearly
            };
            (evidence, Some(closest), differences)
        }
        (Some(_), None) => return None,
        // In another namespace the role would not matter, whatever it allows.
        (None, _) if scope.is_some() => return None,
        (None, _) if roles.read(role_namespace) => (AccessEvidence::RoleMissing, None, Vec::new()),
        (None, _) => (AccessEvidence::RoleUnreadable, None, Vec::new()),
    };
    let object =
        |kind: &str, namespace: Option<&str>, name: &str, uid: Option<&String>| DeliveryObjectRef {
            cluster: cluster.to_string(),
            api_version: Some(API_VERSION.into()),
            kind: kind.to_string(),
            namespace: namespace.map(str::to_string),
            name: name.to_string(),
            uid: uid.cloned(),
        };
    let name = bound.metadata.name.as_deref().unwrap_or_default();
    Some(AccessBinding {
        binding: object(bound.kind, namespace, name, bound.metadata.uid.as_ref()),
        subjects,
        role: object(
            &bound.role.kind,
            role_namespace,
            &bound.role.name,
            role.and_then(|(uid, _)| uid.as_ref()),
        ),
        evidence,
        rule: matched.map(shown),
        differences,
    })
}

/// `appliesToUser` of the RBAC authorizer.
fn names(subject: &Subject, binding: Option<&str>, identity: &AccessIdentity) -> bool {
    match subject.kind.as_str() {
        "User" => subject.name == identity.username,
        "Group" => identity.groups.contains(&subject.name),
        "ServiceAccount" => {
            let own = subject.namespace.as_deref();
            let namespace = own.filter(|name| !name.is_empty()).or(binding);
            namespace.is_some_and(|namespace| {
                identity.username == format!("system:serviceaccount:{namespace}:{}", subject.name)
            })
        }
        _ => false,
    }
}

/// A `RoleBinding` grants only inside its own namespace, whichever role it names.
fn scope_difference(
    binding: Option<&str>,
    target: &RbacAccessReviewTarget,
) -> Option<AccessDifference> {
    let binding = binding?;
    let wanted = match target {
        RbacAccessReviewTarget::Resource { namespace, .. } => namespace.as_deref(),
        RbacAccessReviewTarget::NonResource { .. } => None,
    };
    (wanted != Some(binding)).then(|| AccessDifference {
        field: AccessField::Namespace,
        wanted: wanted.unwrap_or_default().to_string(),
        allowed: vec![binding.to_string()],
    })
}

/// The rule with the fewest differences. The first one wins a tie.
fn nearest<'a>(
    rules: &'a [PolicyRule],
    target: &RbacAccessReviewTarget,
) -> Option<(&'a PolicyRule, Vec<AccessDifference>)> {
    rules
        .iter()
        .filter_map(|rule| Some((rule, differences(rule, target)?)))
        .min_by_key(|(_, differences)| differences.len())
}

/// `None` for a rule about the other kind of target.
pub(super) fn differences(
    rule: &PolicyRule,
    target: &RbacAccessReviewTarget,
) -> Option<Vec<AccessDifference>> {
    let list = |values: Option<&Vec<String>>| values.cloned().unwrap_or_default();
    let mut found = Vec::new();
    let mut check = |field, wanted: &str, allowed: Vec<String>, met: bool| {
        if !met {
            found.push(AccessDifference {
                field,
                wanted: wanted.to_string(),
                allowed,
            });
        }
    };
    let has = |values: &[String], wanted: &str| {
        values.iter().any(|value| value == ALL || value == wanted)
    };
    match target {
        RbacAccessReviewTarget::Resource {
            verb,
            resource,
            api_group,
            subresource,
            name,
            ..
        } => {
            let resources = list(rule.resources.as_ref());
            if resources.is_empty() {
                return None;
            }
            check(
                AccessField::Verb,
                verb,
                rule.verbs.clone(),
                has(&rule.verbs, verb),
            );
            let groups = list(rule.api_groups.as_ref());
            let met = has(&groups, api_group);
            check(AccessField::ApiGroup, api_group, groups, met);
            let (wanted, any_parent) = match subresource {
                Some(subresource) => (
                    format!("{resource}/{subresource}"),
                    Some(format!("{ALL}/{subresource}")),
                ),
                None => (resource.clone(), None),
            };
            let met = has(&resources, &wanted)
                || any_parent.is_some_and(|parent| resources.contains(&parent));
            check(AccessField::Resource, &wanted, resources, met);
            let names = list(rule.resource_names.as_ref());
            let name = name.as_deref().unwrap_or_default();
            // Unlike other fields, a resource name has no wildcard.
            let met = names.is_empty() || names.iter().any(|allowed| allowed == name);
            check(AccessField::ResourceName, name, names, met);
        }
        RbacAccessReviewTarget::NonResource {
            verb,
            non_resource_url,
        } => {
            let urls = list(rule.non_resource_urls.as_ref());
            if urls.is_empty() {
                return None;
            }
            check(
                AccessField::Verb,
                verb,
                rule.verbs.clone(),
                has(&rule.verbs, verb),
            );
            let met = urls.iter().any(|url| {
                let prefix = url.strip_suffix('*');
                url == non_resource_url
                    || prefix.is_some_and(|prefix| non_resource_url.starts_with(prefix))
            });
            check(AccessField::NonResourceUrl, non_resource_url, urls, met);
        }
    }
    Some(found)
}

/// Roles that would allow the operation if they were bound, those with fewer wildcards first.
fn unbound(
    cluster: &str,
    inventory: &Inventory,
    bound: &BTreeSet<(Option<String>, String)>,
    target: &RbacAccessReviewTarget,
) -> Vec<AccessRole> {
    let roles = &inventory.roles;
    let mut found: Vec<(usize, AccessRole)> = roles
        .by_name
        .iter()
        .filter(|(key, _)| !bound.contains(*key))
        // A Role of another namespace cannot be bound here.
        .filter(|((namespace, _), _)| namespace.as_ref().is_none_or(|own| *own == roles.namespace))
        .filter_map(|((namespace, name), (uid, rules))| {
            let (rule, differences) = nearest(rules, target)?;
            if !differences.is_empty() {
                return None;
            }
            let kind = if namespace.is_some() {
                "Role"
            } else {
                "ClusterRole"
            };
            let lists = [
                Some(&rule.verbs),
                rule.api_groups.as_ref(),
                rule.resources.as_ref(),
            ];
            let wildcards = lists.into_iter().flatten().flatten();
            let wildcards = wildcards.filter(|value| *value == ALL).count();
            let object = DeliveryObjectRef {
                cluster: cluster.to_string(),
                api_version: Some(API_VERSION.into()),
                kind: kind.to_string(),
                namespace: namespace.clone(),
                name: name.clone(),
                uid: uid.clone(),
            };
            let found = AccessRole {
                role: object,
                rule: shown(rule),
                binding_gaps: inventory.binding_gaps(namespace.is_none()),
            };
            Some((wildcards, found))
        })
        .collect();
    // The sort is stable, so equal roles stay in name order.
    found.sort_by_key(|(wildcards, _)| *wildcards);
    found.into_iter().map(|(_, role)| role).collect()
}

fn shown(rule: &PolicyRule) -> AccessRule {
    let list = |values: Option<&Vec<String>>| values.cloned().unwrap_or_default();
    AccessRule {
        verbs: rule.verbs.clone(),
        api_groups: list(rule.api_groups.as_ref()),
        resources: list(rule.resources.as_ref()),
        resource_names: list(rule.resource_names.as_ref()),
        non_resource_urls: list(rule.non_resource_urls.as_ref()),
    }
}

/// `partial` is true when some RBAC objects were not read.
pub(super) fn summary(
    decision: Option<&RbacAccessReviewResult>,
    evidence: &Evidence,
    partial: bool,
) -> String {
    let Evidence { matches, near, .. } = *evidence;
    let plural = |count: usize, one: &'static str, more: &'static str| {
        if count == 1 { one } else { more }
    };
    let Some(decision) = decision else {
        return if evidence.bindings.is_empty() {
            "Kubernetes gave no decision.".into()
        } else {
            "Kubernetes gave no decision. The bindings below do not replace one.".into()
        };
    };
    let bindings = plural(matches, "binding matches", "bindings match");
    let unread = "because some RBAC objects were not read";
    let refused = match decision.outcome {
        RbacAccessReviewOutcome::Allowed => {
            return if matches > 0 {
                format!("Kubernetes allows this now, and {matches} observed {bindings} it.")
            } else if partial {
                format!("Kubernetes allows this now. No observed binding explains why, {unread}.")
            } else {
                "Kubernetes allows this now, but no observed binding does. Another authorizer may allow it."
                    .into()
            };
        }
        RbacAccessReviewOutcome::Denied => "Kubernetes denies this now",
        RbacAccessReviewOutcome::NoOpinion => "Kubernetes does not allow this now",
    };
    if matches > 0 {
        return format!(
            "{refused}, although {matches} observed {bindings} it. RBAC may have changed since, or another authorizer decides."
        );
    }
    if near > 0 {
        let close = plural(near, "comes", "come");
        let rest = if partial {
            " Some RBAC objects were not read."
        } else {
            ""
        };
        return format!(
            "{refused}, and no observed binding matches it. {near} {close} close.{rest}"
        );
    }
    if partial {
        return format!("{refused}. No observed binding explains why, {unread}.");
    }
    format!("{refused}, and no observed binding comes close to it.")
}
