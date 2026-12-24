//! The read-only cap of one server deployment (ADR 0056). Kubernetes enforces it through
//! constrained impersonation. This copy refuses the same requests first, so the user learns
//! that the deployment forbids an action and not their own Kubernetes RBAC.

use crate::models::ReadOnlyCap;
use http::{Method, Uri};
use std::sync::OnceLock;

static CAP: OnceLock<ReadOnlyCap> = OnceLock::new();

/// Caps every impersonated request for the rest of the process.
pub fn set_read_only_cap(cap: ReadOnlyCap) {
    CAP.set(cap).expect("the read-only cap is set once");
}

pub fn read_only_cap() -> Option<&'static ReadOnlyCap> {
    CAP.get()
}

/// One Kubernetes action, in RBAC terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapAction<'a> {
    pub verb: &'a str,
    pub group: &'a str,
    pub resource: &'a str,
    pub subresource: Option<&'a str>,
    pub namespace: Option<&'a str>,
}

/// Why this deployment refuses `action`, or `None` when only Kubernetes RBAC decides.
pub fn cap_refusal(action: &CapAction<'_>) -> Option<String> {
    refusal(CAP.get()?, action)
}

pub(crate) fn request_refusal(method: &Method, uri: &Uri) -> Option<String> {
    let cap = CAP.get()?;
    match parse(method, uri.path()) {
        Some(action) => refusal(cap, &action),
        None if *method == Method::GET => None,
        None => Some(message(method.as_str(), "this path")),
    }
}

const REVIEWS: &[(&str, &str)] = &[
    ("authorization.k8s.io", "selfsubjectaccessreviews"),
    ("authorization.k8s.io", "selfsubjectrulesreviews"),
    ("authorization.k8s.io", "subjectaccessreviews"),
    ("authentication.k8s.io", "selfsubjectreviews"),
];

fn refusal(cap: &ReadOnlyCap, action: &CapAction<'_>) -> Option<String> {
    let CapAction {
        verb,
        group,
        resource,
        subresource,
        namespace,
    } = *action;
    let read = matches!(verb, "get" | "list" | "watch");
    let writable = || {
        namespace.is_some_and(|namespace| {
            cap.write_namespaces
                .iter()
                .any(|allowed| allowed == namespace)
        })
    };
    let allowed = match (group, resource, subresource) {
        ("", _, Some("proxy")) => false,
        ("", "pods", Some("exec" | "attach" | "portforward")) => cap.exec,
        ("", "secrets", _) => cap.secrets && (read || writable()),
        ("kubecove.io", "users", None) => read || cap.user_management,
        _ if read => true,
        _ if verb == "create" && REVIEWS.contains(&(group, resource)) => true,
        _ => writable(),
    };
    (!allowed).then(|| {
        let target = subresource.map_or_else(
            || resource.to_owned(),
            |subresource| format!("{resource}/{subresource}"),
        );
        message(verb, &target)
    })
}

fn message(verb: &str, target: &str) -> String {
    format!(
        "Disabled by this KubeCove deployment's read-only mode: {verb} {target}. This is not a Kubernetes RBAC denial."
    )
}

/// The RBAC attributes of an API request, as the API server derives them.
fn parse<'a>(method: &Method, path: &'a str) -> Option<CapAction<'a>> {
    let mut segments = path.trim_matches('/').split('/');
    let group = match segments.next()? {
        "api" => "",
        "apis" => segments.next()?,
        _ => return None,
    };
    segments.next()?;
    let mut rest = segments.collect::<Vec<_>>();
    let mut namespace = None;
    // `namespaces/x/pods` is pods in x, while `namespaces/x/finalize` is a subresource.
    if rest.first() == Some(&"namespaces")
        && rest.len() > 2
        && !matches!(rest[2], "finalize" | "status")
    {
        namespace = Some(rest[1]);
        rest.drain(..2);
    }
    let resource = *rest.first()?;
    let named = rest.len() > 1;
    let verb = match *method {
        // Streaming upgrades are GET; whether a list also watches never changes the decision.
        Method::GET | Method::HEAD => {
            if named {
                "get"
            } else {
                "list"
            }
        }
        Method::POST => "create",
        Method::PUT => "update",
        Method::PATCH => "patch",
        Method::DELETE if named => "delete",
        Method::DELETE => "deletecollection",
        _ => "unknown",
    };
    Some(CapAction {
        verb,
        group,
        resource,
        subresource: rest.get(2).copied(),
        namespace,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(cap: &ReadOnlyCap, method: Method, path: &str) -> bool {
        parse(&method, path).is_none_or(|action| refusal(cap, &action).is_some())
    }

    #[test]
    fn the_default_cap_allows_reads_and_reviews_only() {
        let cap = ReadOnlyCap::default();
        for (method, path) in [
            (Method::GET, "/api/v1/namespaces/dev/pods"),
            (Method::GET, "/api/v1/namespaces/dev/pods/web/log"),
            (Method::GET, "/api/v1/namespaces/dev"),
            (Method::GET, "/apis/apps/v1/deployments"),
            (
                Method::GET,
                "/apis/kubecove.io/v1alpha1/namespaces/kubecove/users",
            ),
            (
                Method::POST,
                "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews",
            ),
            (
                Method::POST,
                "/apis/authentication.k8s.io/v1/selfsubjectreviews",
            ),
        ] {
            assert!(!refused(&cap, method.clone(), path), "{method} {path}");
        }
        for (method, path) in [
            (Method::GET, "/api/v1/namespaces/dev/secrets/token"),
            (Method::GET, "/api/v1/secrets"),
            // WebSocket exec arrives as GET.
            (Method::GET, "/api/v1/namespaces/dev/pods/web/exec"),
            (Method::GET, "/api/v1/namespaces/dev/pods/web/attach"),
            (Method::POST, "/api/v1/namespaces/dev/pods/web/portforward"),
            (
                Method::GET,
                "/api/v1/namespaces/dev/services/web/proxy/admin",
            ),
            (Method::GET, "/api/v1/nodes/n1/proxy/exec"),
            (
                Method::PATCH,
                "/apis/apps/v1/namespaces/dev/deployments/web",
            ),
            (Method::DELETE, "/api/v1/namespaces/dev"),
            (Method::PUT, "/api/v1/namespaces/dev/finalize"),
            (
                Method::POST,
                "/api/v1/namespaces/dev/serviceaccounts/x/token",
            ),
            (
                Method::PATCH,
                "/apis/kubecove.io/v1alpha1/namespaces/kubecove/users/u-1",
            ),
        ] {
            assert!(refused(&cap, method.clone(), path), "{method} {path}");
        }
    }

    #[test]
    fn each_opt_in_opens_only_its_own_actions() {
        let cap = ReadOnlyCap {
            write_namespaces: vec!["dev".into()],
            ..Default::default()
        };
        assert!(!refused(
            &cap,
            Method::PATCH,
            "/apis/apps/v1/namespaces/dev/deployments/web"
        ));
        assert!(refused(
            &cap,
            Method::PATCH,
            "/apis/apps/v1/namespaces/prod/deployments/web"
        ));
        assert!(refused(
            &cap,
            Method::POST,
            "/api/v1/namespaces/dev/secrets"
        ));
        assert!(refused(&cap, Method::POST, "/api/v1/namespaces"));
        let cap = ReadOnlyCap {
            secrets: true,
            exec: true,
            user_management: true,
            ..Default::default()
        };
        assert!(!refused(
            &cap,
            Method::GET,
            "/api/v1/namespaces/dev/secrets/token"
        ));
        assert!(refused(
            &cap,
            Method::PUT,
            "/api/v1/namespaces/dev/secrets/token"
        ));
        assert!(!refused(
            &cap,
            Method::GET,
            "/api/v1/namespaces/dev/pods/web/exec"
        ));
        assert!(!refused(
            &cap,
            Method::PATCH,
            "/apis/kubecove.io/v1alpha1/namespaces/kubecove/users/u-1"
        ));
        assert!(refused(&cap, Method::GET, "/api/v1/nodes/n1/proxy/exec"));
    }
}
