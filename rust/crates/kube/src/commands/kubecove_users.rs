//! The `users.kubecove.io` custom resource (ADR 0056), read by the server's control client
//! and by administrators under their own identity.

use crate::models::{AppError, AppErrorKind};
use chrono::{DateTime, Utc};
use kube::{
    Client,
    api::{Api, ApiResource, DynamicObject, GroupVersionKind},
};
use serde_json::{Value, json};

pub const USERS_GROUP: &str = "kubecove.io";
pub const USERS_VERSION: &str = "v1alpha1";
pub const USERS_PLURAL: &str = "users";
pub const USERS_KIND: &str = "User";

pub fn users_resource() -> ApiResource {
    ApiResource::from_gvk_with_plural(
        &GroupVersionKind::gvk(USERS_GROUP, USERS_VERSION, USERS_KIND),
        USERS_PLURAL,
    )
}

pub fn users_api(client: Client, namespace: &str) -> Api<DynamicObject> {
    Api::namespaced_with(client, namespace, &users_resource())
}

/// The object to create for a sign-in. The admission policy allows `KubeCove`'s own account
/// exactly these fields.
pub fn new_user_object(name: &str, namespace: &str, issuer: &str, subject: &str) -> Value {
    json!({
        "apiVersion": format!("{USERS_GROUP}/{USERS_VERSION}"),
        "kind": USERS_KIND,
        "metadata": { "name": name, "namespace": namespace },
        "spec": { "issuer": issuer, "subject": subject },
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRecord {
    pub name: String,
    pub uid: String,
    pub resource_version: Option<String>,
    pub issuer: String,
    pub subject: String,
    pub kubernetes_username: Option<String>,
    pub groups: Vec<String>,
    pub blocked: bool,
    /// As written, for display.
    pub sign_ins_not_before: Option<String>,
    /// Unix seconds. An unreadable time revokes every sign-in.
    pub not_before_unix: Option<i64>,
    pub display_name: Option<String>,
    pub last_sign_in_time: Option<String>,
}

impl UserRecord {
    pub fn from_object(object: &DynamicObject) -> Result<Self, AppError> {
        let invalid = || {
            AppError::new(
                "a users.kubecove.io object is missing required fields",
                AppErrorKind::InvalidResource,
            )
        };
        let spec = object.data.get("spec").ok_or_else(invalid)?;
        let text =
            |value: &Value, key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
        let status = object.data.get("status").unwrap_or(&Value::Null);
        let sign_ins_not_before = text(spec, "signInsNotBefore");
        Ok(Self {
            name: object.metadata.name.clone().ok_or_else(invalid)?,
            uid: object.metadata.uid.clone().ok_or_else(invalid)?,
            resource_version: object.metadata.resource_version.clone(),
            issuer: text(spec, "issuer").ok_or_else(invalid)?,
            subject: text(spec, "subject").ok_or_else(invalid)?,
            kubernetes_username: text(spec, "kubernetesUsername"),
            groups: spec
                .get("groups")
                .and_then(Value::as_array)
                .map_or_default(|groups| {
                    groups
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                }),
            blocked: spec.get("blocked").is_some_and(|value| *value != false),
            not_before_unix: sign_ins_not_before.as_deref().map(|time| {
                DateTime::parse_from_rfc3339(time)
                    .map_or(i64::MAX, |time| time.with_timezone(&Utc).timestamp())
            }),
            sign_ins_not_before,
            display_name: text(status, "displayName"),
            last_sign_in_time: text(status, "lastSignInTime"),
        })
    }

    /// Whether this object may describe `(issuer, subject)`: exact fields under the exact
    /// deterministic name.
    pub fn belongs_to(&self, issuer: &str, subject: &str) -> bool {
        self.issuer == issuer
            && self.subject == subject
            && self.name == super::identity::user_object_name(issuer, subject)
    }

    /// Whether `signInsNotBefore` revokes a sign-in made at `signed_in_unix`. Both are whole
    /// seconds, so a sign-in in the same second is revoked too.
    pub fn revokes_sign_in(&self, signed_in_unix: u64) -> bool {
        self.not_before_unix
            .is_some_and(|limit| i64::try_from(signed_in_unix).unwrap_or(i64::MAX) <= limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(spec: Value) -> Result<UserRecord, AppError> {
        let object = serde_json::from_value(json!({
            "apiVersion": "kubecove.io/v1alpha1", "kind": "User",
            "metadata": { "name": super::super::identity::user_object_name("i", "s"), "uid": "1" },
            "spec": spec,
        }))
        .unwrap();
        UserRecord::from_object(&object)
    }

    #[test]
    fn a_record_belongs_to_exactly_one_sign_in() {
        let user = record(json!({"issuer": "i", "subject": "s"})).unwrap();
        assert!(user.belongs_to("i", "s"));
        assert!(!user.belongs_to("i", "S"));
        let other = record(json!({"issuer": "i", "subject": "other"})).unwrap();
        assert!(!other.belongs_to("i", "s"), "the spec must match");
        assert!(!other.belongs_to("i", "other"), "the name must match too");
        assert!(record(json!({"issuer": "i"})).is_err());
    }

    #[test]
    fn unreadable_restrictions_fail_closed() {
        let user = record(json!({
            "issuer": "i", "subject": "s", "blocked": "yes", "signInsNotBefore": "soon",
        }))
        .unwrap();
        assert!(user.blocked);
        assert!(user.revokes_sign_in(u64::MAX));
        let user = record(json!({
            "issuer": "i", "subject": "s", "blocked": false,
            "signInsNotBefore": "1970-01-01T00:01:40.5Z",
        }))
        .unwrap();
        assert!(!user.blocked);
        assert!(user.revokes_sign_in(99));
        assert!(user.revokes_sign_in(100));
        assert!(!user.revokes_sign_in(101));
    }
}
