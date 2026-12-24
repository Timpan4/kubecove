//! What a validated ID token says about the user's name and groups (ADR 0039). Nothing here
//! verifies a signature: callers pass only tokens that OIDC validation accepted.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

const MAX_DISPLAY_NAME: usize = 256;

/// Which claims to read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaimRules {
    pub groups_claim: String,
    pub username_claim: Option<String>,
    /// Refuse a token whose claims have the wrong type. Off where Kubernetes itself reads the
    /// token, or where no claim has any effect.
    pub strict: bool,
}

impl Default for ClaimRules {
    fn default() -> Self {
        Self {
            groups_claim: "groups".into(),
            username_claim: None,
            strict: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupsClaim {
    /// The token has no groups claim.
    Absent {
        /// The provider replaced the claim with a pointer, because there are too many groups.
        overage: bool,
    },
    Present(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserClaims {
    pub display_name: Option<String>,
    pub groups: GroupsClaim,
    /// The configured username claim's value.
    pub username: Option<String>,
}

impl Default for UserClaims {
    fn default() -> Self {
        Self {
            display_name: None,
            groups: GroupsClaim::Absent { overage: false },
            username: None,
        }
    }
}

impl UserClaims {
    /// `None` when a claim has the wrong type and the rules are strict.
    pub fn read(id_token: &str, rules: &ClaimRules) -> Option<Self> {
        let payload = URL_SAFE_NO_PAD.decode(id_token.split('.').nth(1)?).ok()?;
        let claims = serde_json::from_slice::<Map<String, Value>>(&payload).ok()?;
        let absent = || GroupsClaim::Absent {
            overage: claims
                .get("_claim_names")
                .is_some_and(|names| names.get(&rules.groups_claim).is_some()),
        };
        let groups = match claims.get(&rules.groups_claim) {
            None => absent(),
            Some(value) => match group_list(value) {
                Some(groups) => GroupsClaim::Present(groups),
                None if rules.strict => return None,
                None => absent(),
            },
        };
        let username = match rules.username_claim.as_ref().map(|name| claims.get(name)) {
            Some(Some(Value::String(username))) => Some(username.clone()),
            Some(Some(_)) if rules.strict => return None,
            _ => None,
        };
        Some(Self {
            display_name: claims
                .get("name")
                .and_then(Value::as_str)
                .and_then(display_name),
            groups,
            username,
        })
    }

    /// Whether both state the same username and groups, in any order. The display name grants
    /// nothing.
    pub fn same_access(&self, other: &Self) -> bool {
        let set = |claims: &Self| match &claims.groups {
            GroupsClaim::Present(groups) => groups.iter().cloned().collect::<BTreeSet<_>>(),
            GroupsClaim::Absent { .. } => BTreeSet::new(),
        };
        self.username == other.username && set(self) == set(other)
    }

    /// Whether a refreshed token still says everything the previous one said. A provider that
    /// leaves the groups out of refreshed tokens has not said that the groups are empty.
    pub fn confirms(&self, previous: &Self) -> bool {
        let groups = matches!(self.groups, GroupsClaim::Present(_))
            || matches!(previous.groups, GroupsClaim::Absent { .. });
        groups && (self.username.is_some() || previous.username.is_none())
    }
}

fn group_list(value: &Value) -> Option<Vec<String>> {
    match value {
        Value::String(group) => Some(vec![group.clone()]),
        Value::Array(groups) => groups
            .iter()
            .map(|group| group.as_str().map(str::to_owned))
            .collect(),
        _ => None,
    }
}

/// Display text only, never an identity.
fn display_name(name: &str) -> Option<String> {
    let name = name
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_DISPLAY_NAME)
        .collect::<String>();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn token(claims: &Value) -> String {
        format!("e30.{}.sig", URL_SAFE_NO_PAD.encode(claims.to_string()))
    }

    fn strict() -> ClaimRules {
        ClaimRules {
            username_claim: Some("login".into()),
            strict: true,
            ..ClaimRules::default()
        }
    }

    fn read(claims: &Value) -> Option<UserClaims> {
        UserClaims::read(&token(claims), &strict())
    }

    #[test]
    fn groups_may_be_a_string_a_list_or_missing() {
        let groups = |claims: Value| read(&claims).unwrap().groups;
        assert_eq!(
            groups(json!({"groups": "dev"})),
            GroupsClaim::Present(vec!["dev".into()])
        );
        // Kept exactly: the policy decides what an odd name means.
        assert_eq!(
            groups(json!({"groups": [" system:masters", "Dev"]})),
            GroupsClaim::Present(vec![" system:masters".into(), "Dev".into()])
        );
        assert_eq!(groups(json!({"groups": []})), GroupsClaim::Present(vec![]));
        assert_eq!(groups(json!({})), GroupsClaim::Absent { overage: false });
        assert_eq!(
            groups(json!({"_claim_names": {"groups": "src1"}})),
            GroupsClaim::Absent { overage: true }
        );
        assert_eq!(
            groups(json!({"_claim_names": {"other": "src1"}})),
            GroupsClaim::Absent { overage: false }
        );
    }

    #[test]
    fn malformed_claims_refuse_the_sign_in_only_where_kubecove_uses_them() {
        for claims in [
            json!({"groups": {"dev": true}}),
            json!({"groups": ["dev", 1]}),
            json!({"groups": null}),
            json!({"login": 7}),
        ] {
            assert!(read(&claims).is_none(), "{claims}");
            assert!(UserClaims::read(&token(&claims), &ClaimRules::default()).is_some());
        }
    }

    #[test]
    fn an_omitted_claim_is_not_an_empty_one() {
        let present = read(&json!({"groups": ["dev"], "login": "anna"})).unwrap();
        let empty = read(&json!({"groups": [], "login": "anna"})).unwrap();
        let omitted = read(&json!({"login": "anna"})).unwrap();
        let unnamed = read(&json!({"groups": ["dev"]})).unwrap();
        assert!(empty.confirms(&present));
        assert!(!omitted.confirms(&present));
        assert!(!unnamed.confirms(&present));
        assert!(omitted.confirms(&omitted));
        assert!(present.confirms(&omitted));
    }

    #[test]
    fn display_names_lose_control_characters() {
        let claims = read(&json!({"name": " An\u{7}na\n"})).unwrap();
        assert_eq!(claims.display_name.as_deref(), Some("Anna"));
    }
}
