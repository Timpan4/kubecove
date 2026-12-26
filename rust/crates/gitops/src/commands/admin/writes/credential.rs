//! Credentials by reference. The review keeps the identity of a Secret. Its values are read inside
//! the confirmed write and go nowhere else, so no message here may hold one.
use super::invalid;
use super::secrets::{self, SECRET_TYPE};
use crate::commands::helpers::validate_path_segment;
use crate::models::{AppError, GitOpsCredentialReference};
use futures_util::FutureExt;
use k8s_openapi::ByteString;
use kube::Client;
use kubecove_kube::commands::plan::{SealedBuild, SealedValues};
use serde_json::Value;
use std::collections::BTreeMap;

type Fields = BTreeMap<String, ByteString>;

/// What Argo CD signs in to a repository with.
const REPOSITORY_FIELDS: [&str; 10] = [
    "username",
    "password",
    "bearerToken",
    "sshPrivateKey",
    "tlsClientCertData",
    "tlsClientCertKey",
    "githubAppID",
    "githubAppInstallationID",
    "githubAppPrivateKey",
    "gcpServiceAccountKey",
];
/// Without it, Argo CD would send the key of a private GitHub server to github.com.
const GITHUB_SERVER: &str = "githubAppEnterpriseBaseUrl";
const DESTINATION_FIELD: &str = "config";

/// The Secret as it was when the user reviewed the change.
#[derive(Clone)]
pub(super) struct Reference {
    namespace: String,
    name: String,
    uid: String,
    resource_version: String,
}

impl Reference {
    /// Reads metadata only, which needs the same `get secrets` as the value does later.
    pub(super) async fn review(
        client: &Client,
        namespace: &str,
        reference: &GitOpsCredentialReference,
    ) -> Result<Self, AppError> {
        let GitOpsCredentialReference::Secret { name, uid } = reference;
        validate_path_segment(name, "credential Secret")?;
        let metadata = secrets::metadata(client, namespace, name).await?;
        if metadata.uid.as_ref() != Some(uid) {
            return Err(invalid(format!(
                "Another Secret replaced {name}. Pick the credential again."
            )));
        }
        if metadata
            .labels
            .is_some_and(|labels| labels.contains_key(SECRET_TYPE))
        {
            return Err(invalid(format!(
                "Secret {name} already registers a connection in Argo CD. Pick one that only holds the credential."
            )));
        }
        let resource_version = metadata
            .resource_version
            .filter(|version| !version.is_empty())
            .ok_or_else(|| invalid(format!("Secret {name} has no resourceVersion.")))?;
        Ok(Self {
            namespace: namespace.to_owned(),
            name: name.clone(),
            uid: uid.clone(),
            resource_version,
        })
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    async fn read(&self, client: &Client) -> Result<Fields, AppError> {
        let secret = secrets::with_values(client, &self.namespace, &self.name).await?;
        let metadata = &secret.metadata;
        if metadata.uid.as_ref() != Some(&self.uid)
            || metadata.resource_version.as_ref() != Some(&self.resource_version)
        {
            return Err(invalid(format!(
                "Credential Secret {} changed since the review. Review the change again.",
                self.name
            )));
        }
        Ok(secret.data.unwrap_or_default())
    }
}

/// `registered` names the Secret whose credential is replaced.
pub(super) fn repository(reference: Option<Reference>, registered: Option<String>) -> SealedBuild {
    Box::new(move |client: Client| {
        let (reference, registered) = (reference.clone(), registered.clone());
        async move {
            let Some(reference) = reference else {
                return Ok(SealedValues::new(Fields::new()));
            };
            repository_values(&client, &reference, registered.as_deref())
                .await
                .map(SealedValues::new)
        }
        .boxed()
    })
}

pub(super) fn destination(reference: Reference) -> SealedBuild {
    Box::new(move |client: Client| {
        let reference = reference.clone();
        async move {
            let mut fields = reference.read(&client).await?;
            let Some(config) = fields.remove(DESTINATION_FIELD) else {
                return Err(invalid(format!(
                    "Secret {} has no key {DESTINATION_FIELD} with the Argo CD cluster configuration.",
                    reference.name
                )));
            };
            check_destination(&reference.name, &config.0)?;
            Ok(SealedValues::new(Fields::from([(
                DESTINATION_FIELD.to_owned(),
                config,
            )])))
        }
        .boxed()
    })
}

async fn repository_values(
    client: &Client,
    reference: &Reference,
    registered: Option<&str>,
) -> Result<Fields, AppError> {
    let mut found = reference.read(client).await?;
    if registered.is_none() && found.contains_key(GITHUB_SERVER) {
        return Err(invalid(format!(
            "Secret {} names its own GitHub server. KubeCove cannot register that.",
            reference.name
        )));
    }
    let server = found.remove(GITHUB_SERVER);
    keep_credential(&mut found);
    if found.is_empty() {
        return Err(invalid(format!(
            "Secret {} holds no repository credential. Argo CD reads keys such as username, password or sshPrivateKey.",
            reference.name
        )));
    }
    if let Some(name) = registered {
        // A field that only the old credential has would stay and be used with the new one.
        let mut current = secrets::with_values(client, &reference.namespace, name)
            .await?
            .data
            .unwrap_or_default();
        if current.get(GITHUB_SERVER) != server.as_ref() {
            return Err(invalid(
                "The credential and repository must use the same GitHub server.",
            ));
        }
        keep_credential(&mut current);
        if !current.is_empty() && !current.keys().eq(found.keys()) {
            return Err(invalid(format!(
                "Secret {} has other keys than the credential in use. To change how Argo CD signs in, register the repository again.",
                reference.name
            )));
        }
    }
    Ok(found)
}

fn keep_credential(fields: &mut Fields) {
    fields.retain(|key, value| REPOSITORY_FIELDS.contains(&key.as_str()) && !value.0.is_empty());
}

/// The review cannot show this value, so it may only hold a sign-in: no program that Argo CD would
/// run, no proxy and no skipped certificate check.
fn check_destination(name: &str, config: &[u8]) -> Result<(), AppError> {
    let unusable = || {
        invalid(format!(
            "Key {DESTINATION_FIELD} of Secret {name} is not an Argo CD cluster configuration with a sign-in."
        ))
    };
    let config: Value = serde_json::from_slice(config).map_err(|_| unusable())?;
    let config = config.as_object().ok_or_else(unusable)?;
    let no_tls = serde_json::Map::new();
    let tls = match config.get("tlsClientConfig") {
        None | Some(Value::Null) => &no_tls,
        Some(tls) => tls.as_object().ok_or_else(unusable)?,
    };
    let known = config.keys().all(|key| {
        matches!(
            key.as_str(),
            "username"
                | "password"
                | "bearerToken"
                | "tlsClientConfig"
                | "awsAuthConfig"
                | "disableCompression"
        )
    }) && tls.keys().all(|key| {
        matches!(
            key.as_str(),
            "insecure" | "serverName" | "caData" | "certData" | "keyData"
        )
    });
    let verified = matches!(
        tls.get("insecure"),
        None | Some(Value::Null | Value::Bool(false))
    );
    if !known || !verified {
        return Err(invalid(format!(
            "Secret {name} sets more than a sign-in, such as a program to run, a proxy or skipped certificate checks. KubeCove does not send that, because the review cannot show it."
        )));
    }
    let signs_in = ["username", "bearerToken", "awsAuthConfig"]
        .iter()
        .any(|key| config.contains_key(*key))
        || tls.contains_key("certData");
    if signs_in { Ok(()) } else { Err(unusable()) }
}
