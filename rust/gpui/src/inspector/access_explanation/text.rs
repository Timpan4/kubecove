//! The words of an access explanation. `access-explanation.ts` builds the same lines.
use kubecove_lib::models::{
    AccessBinding, AccessDifference, AccessEvidence, AccessExplanation, AccessField, AccessRole,
    AccessRule, DeliveryObjectRef, RbacAccessReviewOutcome, RbacAccessReviewTarget,
};

/// The fixed line below every explanation.
pub(super) const ACCESS_LIMIT: &str = "Bindings and roles are evidence, not a guarantee. The API server decides each request, and admission can still refuse it.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Decision {
    Allowed,
    Denied,
    /// The API server allows only what an authorizer allows, so no opinion is not allowed.
    NotAllowed,
    /// There is no fresh decision. This is never a denial.
    NotDecided,
}

impl Decision {
    pub(super) fn of(explanation: &AccessExplanation) -> Self {
        match explanation.decision.as_ref().map(|result| result.outcome) {
            Some(RbacAccessReviewOutcome::Allowed) => Self::Allowed,
            Some(RbacAccessReviewOutcome::Denied) => Self::Denied,
            Some(RbacAccessReviewOutcome::NoOpinion) => Self::NotAllowed,
            None => Self::NotDecided,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Allowed => "Allowed",
            Self::Denied => "Denied",
            Self::NotAllowed => "Not allowed",
            Self::NotDecided => "Not decided",
        }
    }
}

/// One binding or role.
pub(super) struct Item {
    pub title: String,
    pub label: &'static str,
    pub lines: Vec<String>,
}

/// `get deployments.apps payments-api in payments`.
pub(super) fn operation(target: &RbacAccessReviewTarget) -> String {
    match target {
        RbacAccessReviewTarget::NonResource {
            verb,
            non_resource_url,
        } => format!("{verb} {non_resource_url}"),
        RbacAccessReviewTarget::Resource {
            verb,
            resource,
            api_group,
            namespace,
            subresource,
            name,
        } => {
            let part = |before: &str, value: Option<&str>| {
                let value = value.filter(|value| !value.is_empty());
                value.map_or_else(String::new, |value| format!("{before}{value}"))
            };
            let group = part(".", Some(api_group.as_str()));
            let subresource = part("/", subresource.as_deref());
            let name = part(" ", name.as_deref());
            let scope = namespace.as_deref().filter(|name| !name.is_empty());
            let scope = scope.map_or("cluster-wide".to_owned(), |name| format!("in {name}"));
            format!("{verb} {resource}{group}{subresource}{name} {scope}")
        }
    }
}

pub(super) fn binding(item: &AccessBinding) -> Item {
    let subjects = item.subjects.iter().map(|subject| {
        let namespace = subject.namespace.as_deref();
        titled(&subject.kind, namespace, &subject.name)
    });
    let subjects: Vec<_> = subjects.collect();
    let mut lines = vec![
        format!("Names {}", subjects.join(", ")),
        format!("Refers to {}", title(&item.role)),
    ];
    lines.extend(
        item.rule
            .iter()
            .map(|rule| format!("Rule: {}", rule_text(rule))),
    );
    lines.extend(item.differences.iter().map(difference));
    Item {
        title: title(&item.binding),
        label: match item.evidence {
            AccessEvidence::Matches => "Matches",
            AccessEvidence::Nearly => "Nearly matches",
            AccessEvidence::RoleUnreadable => "Role not read",
            AccessEvidence::RoleMissing => "Role does not exist",
        },
        lines,
    }
}

pub(super) fn role(item: &AccessRole) -> Item {
    let mut lines = vec![format!("Rule: {}", rule_text(&item.rule))];
    lines.extend(item.binding_gaps.iter().map(|gap| gap.message.clone()));
    Item {
        title: title(&item.role),
        label: if item.binding_gaps.is_empty() {
            "Not bound to you here"
        } else {
            "Binding not known"
        },
        lines,
    }
}

fn title(object: &DeliveryObjectRef) -> String {
    titled(&object.kind, object.namespace.as_deref(), &object.name)
}

fn titled(kind: &str, namespace: Option<&str>, name: &str) -> String {
    match namespace.filter(|namespace| !namespace.is_empty()) {
        Some(namespace) => format!("{kind} {namespace}/{name}"),
        None => format!("{kind} {name}"),
    }
}

fn rule_text(rule: &AccessRule) -> String {
    let verbs = rule.verbs.join(", ");
    if !rule.non_resource_urls.is_empty() {
        return format!("{verbs} · {}", rule.non_resource_urls.join(", "));
    }
    let groups = or_empty(&rule.api_groups, "core");
    let resources = rule.resources.join(", ");
    let names = match rule.resource_names.as_slice() {
        [] => String::new(),
        names => format!(" · only {}", names.join(", ")),
    };
    format!("{verbs} · {groups}/{resources}{names}")
}

/// The values, with `empty` for each empty one.
fn or_empty(values: &[String], empty: &str) -> String {
    let values = values.iter().map(|value| match value.as_str() {
        "" => empty,
        value => value,
    });
    values.collect::<Vec<_>>().join(", ")
}

fn difference(item: &AccessDifference) -> String {
    let (field, empty) = match item.field {
        AccessField::Verb => ("Verb", "none"),
        AccessField::ApiGroup => ("API group", "core"),
        AccessField::Resource => ("Resource", "none"),
        AccessField::ResourceName => ("Name", "any name"),
        AccessField::Namespace => ("Namespace", "cluster-wide"),
        AccessField::NonResourceUrl => ("URL", "none"),
    };
    let or = |text: &str| match text {
        "" => empty.to_owned(),
        text => text.to_owned(),
    };
    format!(
        "{field}: needs {}, has {}",
        or(&item.wanted),
        or(&or_empty(&item.allowed, empty))
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn only_a_refusal_reads_as_denied() {
        let decision = |decision: Value| {
            let explanation = json!({
                "cluster": "c", "readAt": "", "summary": "", "decision": decision,
                "target": {"kind": "nonResource", "verb": "get", "nonResourceUrl": "/healthz"},
                "bindings": [], "omittedBindings": 0, "unboundRoles": [], "omittedRoles": 0, "gaps": [],
            });
            Decision::of(&serde_json::from_value(explanation).unwrap()).label()
        };
        assert_eq!(decision(json!({"outcome": "denied"})), "Denied");
        assert_eq!(decision(json!({"outcome": "noOpinion"})), "Not allowed");
        assert_eq!(decision(Value::Null), "Not decided");
    }

    #[test]
    fn an_empty_scope_is_named() {
        let text = |target: Value| operation(&serde_json::from_value(target).unwrap());
        assert_eq!(
            text(json!({
                "kind": "resource", "verb": "create", "resource": "pods", "apiGroup": "",
                "subresource": "exec", "name": "web-0", "namespace": "payments",
            })),
            "create pods/exec web-0 in payments"
        );
        assert_eq!(
            text(json!({"kind": "resource", "verb": "list", "resource": "nodes"})),
            "list nodes cluster-wide"
        );
        let differs = |field: &str, wanted: &str, allowed: &[&str]| {
            let item = json!({"field": field, "wanted": wanted, "allowed": allowed});
            difference(&serde_json::from_value(item).unwrap())
        };
        assert_eq!(
            differs("apiGroup", "apps", &[""]),
            "API group: needs apps, has core"
        );
        assert_eq!(
            differs("namespace", "", &["payments"]),
            "Namespace: needs cluster-wide, has payments"
        );
        assert_eq!(
            differs("resourceName", "", &["web"]),
            "Name: needs any name, has web"
        );
    }
}
