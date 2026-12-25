//! Kubernetes identities `KubeCove` may act as (ADR 0056): name checks, the immutable
//! [`EffectiveIdentity`] of an impersonated session, and deterministic `User` names.

use crate::models::{AppError, AppErrorKind};
use http::{HeaderName, HeaderValue};
use ring::digest::{Context, SHA256};
use std::{fmt, sync::Arc};

/// Sent for a user who has groups but no Kubernetes username. Never bind roles to it.
pub const PLACEHOLDER_USERNAME: &str = "kubecove:user";
const KUBECOVE_PREFIX: &str = "kubecove:";
const SYSTEM_PREFIX: &str = "system:";
const IMPERSONATE_USER: &str = "impersonate-user";
const IMPERSONATE_GROUP: &str = "impersonate-group";
// Kubernetes percent-decodes the part after `Impersonate-Extra-`.
const IMPERSONATE_SUBJECT: &str = "impersonate-extra-kubecove.io%2fsubject";
/// Every header that selects an impersonated identity starts with this.
pub(crate) const IMPERSONATE_HEADER_PREFIX: &str = "impersonate-";
pub(crate) const SUBJECT_EXTRA: &str = "kubecove.io/subject";

/// Whether HTTP carries `value` to Kubernetes unchanged. Go strips outer whitespace from
/// header values, so ` system:masters` would otherwise pass a prefix check here and arrive
/// as `system:masters`.
pub fn is_transmissible_name(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with(' ')
        && !value.ends_with(' ')
        && value.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
}

pub fn is_system_name(value: &str) -> bool {
    value.starts_with(SYSTEM_PREFIX)
}

pub fn is_kubecove_name(value: &str) -> bool {
    value.starts_with(KUBECOVE_PREFIX)
}

/// The `metadata.name` of the `User` for one sign-in: 128 bits of SHA-256 over the
/// length-prefixed issuer and subject. `GitOps` users compute the same name.
pub fn user_object_name(issuer: &str, subject: &str) -> String {
    object_name("u-", &digest(b"", &[issuer.as_bytes(), subject.as_bytes()]))
}

/// The only `metadata.name` a `Workspace` of `user` with this ID may have.
pub fn workspace_object_name(user: &str, id: &str) -> String {
    object_name(
        "w-",
        &digest(b"workspace", &[user.as_bytes(), id.as_bytes()]),
    )
}

fn object_name(prefix: &str, digest: &[u8; 32]) -> String {
    let mut name = String::with_capacity(34);
    name.push_str(prefix);
    for byte in &digest[..16] {
        use fmt::Write as _;
        let _ = write!(name, "{byte:02x}");
    }
    name
}

pub(crate) fn digest(domain: &[u8], values: &[&[u8]]) -> [u8; 32] {
    let mut hasher = Context::new(&SHA256);
    hasher.update(domain);
    for value in values {
        hasher.update(&(value.len() as u64).to_be_bytes());
        hasher.update(value);
    }
    let mut bytes = [0; 32];
    bytes.copy_from_slice(hasher.finish().as_ref());
    bytes
}

/// The username, groups and audit subject one session impersonates. It cannot change;
/// a session whose identity would change ends instead.
#[derive(Clone, PartialEq, Eq)]
pub struct EffectiveIdentity {
    username: String,
    groups: Vec<String>,
    subject: String,
    digest: [u8; 32],
    headers: Vec<(HeaderName, HeaderValue)>,
}

impl fmt::Debug for EffectiveIdentity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EffectiveIdentity")
            .field("groups", &self.groups.len())
            .finish_non_exhaustive()
    }
}

impl EffectiveIdentity {
    /// Refuses names Kubernetes would read differently, every `system:` name, and every
    /// `kubecove:` username except the placeholder.
    pub fn new(username: &str, mut groups: Vec<String>, subject: &str) -> Result<Self, AppError> {
        let refused = |what: &str| {
            AppError::new(
                format!("KubeCove does not impersonate this {what}"),
                AppErrorKind::Forbidden,
            )
        };
        if !is_transmissible_name(username)
            || is_system_name(username)
            || (is_kubecove_name(username) && username != PLACEHOLDER_USERNAME)
        {
            return Err(refused("username"));
        }
        if !is_transmissible_name(subject) {
            return Err(refused("subject"));
        }
        groups.sort_unstable();
        groups.dedup();
        if groups
            .iter()
            .any(|group| !is_transmissible_name(group) || is_system_name(group))
        {
            return Err(refused("group"));
        }
        let header = |name: &'static str, value: &str| {
            HeaderValue::from_str(value)
                .map(|value| (HeaderName::from_static(name), value))
                .map_err(|_| refused("identity"))
        };
        let mut headers = vec![
            header(IMPERSONATE_USER, username)?,
            header(IMPERSONATE_SUBJECT, subject)?,
        ];
        for group in &groups {
            headers.push(header(IMPERSONATE_GROUP, group)?);
        }
        let mut values = vec![username.as_bytes(), subject.as_bytes()];
        values.extend(groups.iter().map(String::as_bytes));
        Ok(Self {
            digest: digest(b"kubecove-effective-identity-v1", &values),
            username: username.to_owned(),
            subject: subject.to_owned(),
            groups,
            headers,
        })
    }

    pub fn username(&self) -> &str {
        &self.username
    }

    /// Sorted, without duplicates.
    pub fn groups(&self) -> &[String] {
        &self.groups
    }

    pub fn subject(&self) -> &str {
        &self.subject
    }

    pub(crate) fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    pub(crate) fn headers(&self) -> &[(HeaderName, HeaderValue)] {
        &self.headers
    }
}

/// Whom one session acts as. Like [`EffectiveIdentity`], it cannot change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionIdentities {
    home: Arc<EffectiveIdentity>,
    provider: Option<Arc<EffectiveIdentity>>,
}

impl SessionIdentities {
    /// `home` counts in `KubeCove`'s own cluster. `provider` leaves out every username and
    /// group that `KubeCove` assigned, and is `None` when nothing usable remains.
    pub fn new(home: Arc<EffectiveIdentity>, provider: Option<Arc<EffectiveIdentity>>) -> Self {
        Self { home, provider }
    }

    pub fn home(&self) -> &Arc<EffectiveIdentity> {
        &self.home
    }

    /// The identity for a registered cluster.
    pub fn remote(&self, use_assigned: bool) -> Option<&Arc<EffectiveIdentity>> {
        if use_assigned {
            Some(&self.home)
        } else {
            self.provider.as_ref()
        }
    }
}

/// An identity for `KubeCove`'s own cluster only.
impl From<Arc<EffectiveIdentity>> for SessionIdentities {
    fn from(home: Arc<EffectiveIdentity>) -> Self {
        Self::new(home, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_names_are_published_and_length_prefixed() {
        // Documented for GitOps in docs/kubernetes-users.md; changing it orphans every User.
        assert_eq!(
            user_object_name("https://id.example.com/", "6f1c0b7e"),
            "u-6dad79fe775e363fde77c741e01a6e4f"
        );
        assert_ne!(user_object_name("ab", "c"), user_object_name("a", "bc"));
        assert_eq!(user_object_name("a", "b").len(), 34);
    }

    #[test]
    fn names_kubernetes_would_read_differently_are_refused() {
        for name in [
            "",
            " system:masters",
            "admins ",
            "\tadmins",
            "a\nb",
            "a\u{7f}",
            "admïns",
        ] {
            assert!(!is_transmissible_name(name), "{name:?}");
            assert!(EffectiveIdentity::new("anna", vec![name.into()], "s").is_err());
            assert!(EffectiveIdentity::new(name, vec![], "s").is_err());
            assert!(EffectiveIdentity::new("anna", vec![], name).is_err());
        }
        assert!(is_transmissible_name("CN=Team A,OU=x"));
    }

    #[test]
    fn system_names_and_other_kubecove_usernames_are_never_impersonated() {
        for name in [
            "system:masters",
            "system:nodes",
            "system:authenticated",
            "system:serviceaccount:kube-system:default",
        ] {
            assert!(EffectiveIdentity::new(name, vec![], "s").is_err());
            assert!(EffectiveIdentity::new("anna", vec![name.into()], "s").is_err());
        }
        assert!(EffectiveIdentity::new("kubecove:admin", vec![], "s").is_err());
        let identity = EffectiveIdentity::new(
            PLACEHOLDER_USERNAME,
            vec!["kubecove:viewers".into(), "a".into(), "a".into()],
            "s",
        )
        .unwrap();
        assert_eq!(identity.groups(), ["a", "kubecove:viewers"]);
    }

    #[test]
    fn the_digest_separates_every_part() {
        let of = |user: &str, groups: &[&str], subject: &str| {
            *EffectiveIdentity::new(
                user,
                groups.iter().map(|group| (*group).to_owned()).collect(),
                subject,
            )
            .unwrap()
            .digest()
        };
        assert_eq!(of("a", &["x", "y"], "s"), of("a", &["y", "x"], "s"));
        assert_ne!(of("a", &["x", "y"], "s"), of("a", &["x y"], "s"));
        assert_ne!(of("a", &["x"], "s"), of("a", &["x"], "t"));
        assert_ne!(of("a", &["x"], "s"), of("b", &["x"], "s"));
    }
}
