//! Repositories and destinations, each registered by one Secret.
use super::credential::{self, Reference};
use super::dependents::{self, Used, address, template_length};
use super::secrets::{self, Registration, SECRET_TYPE};
use super::{Owner, invalid, refuse};
use crate::commands::delivery::redact::without_credentials;
use crate::commands::helpers::{sha256_hex, validate_path_segment};
use crate::models::{
    AppError, GitOpsAdminTarget, GitOpsCredentialReference, PlanObjectRef, PlanOperation,
};
use kubecove_kube::commands::plan::{
    PlanItemMeta, PlanReviewer, SealedBuild, SealedValues, object_ref,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const IN_CLUSTER: &str = "in-cluster";
const UNCHECKED_CREDENTIAL: &str =
    "The dry run did not include the credential, so the confirmed write can still be refused.";
const UNENCRYPTED: &str = "Argo CD reaches this address over http and would send the credential unencrypted. Register it again with an encrypted address.";
const IN_CLUSTER_REASON: &str = "This is the cluster Argo CD runs in. A wrong connection here can lock everyone out of its Applications, so KubeCove does not change it.";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Connection {
    Repository,
    Destination,
}

impl Connection {
    fn noun(self) -> &'static str {
        match self {
            Self::Repository => "repository",
            Self::Destination => "destination",
        }
    }

    fn registers(self, secret_type: &str) -> bool {
        match self {
            Self::Repository => matches!(secret_type, "repository" | "repo-creds"),
            Self::Destination => secret_type == "cluster",
        }
    }

    fn used(self, registration: &Registration) -> Used<'_> {
        match self {
            Self::Repository => Used::Repository {
                url: registration.url.as_deref().unwrap_or_default(),
                prefix: registration.secret_type == "repo-creds",
            },
            Self::Destination => Used::Destination {
                name: registration.name.as_deref(),
                server: registration.server.as_deref(),
                labels: registration.live.metadata.labels.as_ref(),
            },
        }
    }

    fn unencrypted(self, registration: &Registration) -> bool {
        let address = match self {
            Self::Repository => registration.url.as_deref(),
            Self::Destination => registration.server.as_deref(),
        };
        address
            .and_then(|address| address.trim().split_once("://"))
            .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("http"))
    }

    /// What the user knows it by, without credentials.
    fn shown(self, registration: &Registration) -> String {
        let value = match self {
            Self::Repository => registration.url.as_ref().or(registration.name.as_ref()),
            Self::Destination => registration.name.as_ref().or(registration.server.as_ref()),
        };
        value.map_or_else(
            || format!("this {}", self.noun()),
            |value| without_credentials(value),
        )
    }
}

pub(super) async fn register_repository(
    plan: &mut PlanReviewer,
    namespace: &str,
    name: &str,
    url: &str,
    repository_type: &str,
    credential: Option<&GitOpsCredentialReference>,
) -> Result<(), AppError> {
    let name = required_name(name)?;
    let url = url.trim();
    check_repository(url, repository_type)?;
    if credential.is_some() && url.starts_with("http://") {
        return Err(invalid(
            "Use an https or ssh address. Argo CD would send the credential unencrypted.",
        ));
    }
    let client = plan.client();
    let registered = secrets::list(&client, namespace, "repository").await?;
    let reference = match credential {
        Some(credential) => Some(Reference::review(&client, namespace, credential).await?),
        None => None,
    };
    let shape = registration(
        namespace,
        &secret_name("repo", url),
        "repository",
        &json!({ "name": name, "url": url, "type": repository_type }),
    );
    let mut meta = PlanItemMeta::new(
        PlanOperation::Create,
        format!("Registers repository {name} at {url} in Argo CD."),
    );
    if let Some(reference) = &reference {
        meta.notices.extend(credential_notices(reference));
    } else {
        let templates = secrets::list(&client, namespace, "repo-creds").await?;
        meta.notices.push(inherited(&templates, url)?);
    }
    let duplicate = registered.iter().find(|registration| {
        registration
            .url
            .as_deref()
            .is_some_and(|known| address(known) == address(url))
    });
    if let Some(duplicate) = duplicate {
        let reason = already_registered(duplicate, "This address");
        refuse(plan, planned(&shape), reason, meta);
        return Ok(());
    }
    let build = if url.starts_with("http://") {
        public_http_repository(namespace.to_owned(), url.to_owned())
    } else {
        credential::repository(reference, None)
    };
    Box::pin(plan.sealed(&secrets::api_resource(), None, shape, build, meta)).await
}

pub(super) async fn register_destination(
    plan: &mut PlanReviewer,
    namespace: &str,
    name: &str,
    server: &str,
    credential: &GitOpsCredentialReference,
) -> Result<(), AppError> {
    let name = required_name(name)?;
    let server = server.trim();
    check_server(server)?;
    let shape = registration(
        namespace,
        &secret_name("cluster", server),
        "cluster",
        &json!({ "name": name, "server": server }),
    );
    let mut meta = PlanItemMeta::new(
        PlanOperation::Create,
        format!("Registers cluster {name} at {server} as a destination of Argo CD."),
    );
    if name == IN_CLUSTER || is_in_cluster(server) {
        refuse(plan, planned(&shape), IN_CLUSTER_REASON.into(), meta);
        return Ok(());
    }
    let client = plan.client();
    let registered = secrets::list(&client, namespace, "cluster").await?;
    let reference = Reference::review(&client, namespace, credential).await?;
    meta.notices.extend(credential_notices(&reference));
    let duplicate = registered.iter().find_map(|registration| {
        let same = |known: &Option<String>, wanted: &str| {
            known
                .as_deref()
                .is_some_and(|known| address(known) == address(wanted))
        };
        if same(&registration.server, server) {
            Some((registration, "This address"))
        } else if same(&registration.name, name) {
            Some((registration, "This name"))
        } else {
            None
        }
    });
    if let Some((duplicate, what)) = duplicate {
        let reason = already_registered(duplicate, what);
        refuse(plan, planned(&shape), reason, meta);
        return Ok(());
    }
    // Cluster generators act on the new Secret as soon as it exists.
    let labels = BTreeMap::from([(SECRET_TYPE.to_owned(), "cluster".to_owned())]);
    let used = Used::Destination {
        name: Some(name),
        server: Some(server),
        labels: Some(&labels),
    };
    let found = dependents::find(&client, namespace, &used).await?;
    meta.notices.extend(found.arrival());
    let build = credential::destination(reference);
    Box::pin(plan.sealed(&secrets::api_resource(), None, shape, build, meta)).await
}

pub(super) async fn rotate(
    plan: &mut PlanReviewer,
    namespace: &str,
    connection: Connection,
    target: &GitOpsAdminTarget,
    credential: &GitOpsCredentialReference,
) -> Result<(), AppError> {
    let client = plan.client();
    let registration = registered(plan, namespace, connection, target).await?;
    let shown = connection.shown(&registration);
    let meta = PlanItemMeta::new(
        PlanOperation::Edit,
        format!(
            "Replaces the credential that Argo CD uses for {} {shown}. Its address and other settings stay.",
            connection.noun()
        ),
    );
    let Some(mut meta) = changeable(plan, connection, &registration, meta) else {
        return Ok(());
    };
    if connection.unencrypted(&registration) {
        let target = object_ref(&registration.live);
        refuse(plan, target, UNENCRYPTED.into(), meta);
        return Ok(());
    }
    let reference = Reference::review(&client, namespace, credential).await?;
    meta.notices.extend(credential_notices(&reference));
    let used = connection.used(&registration);
    meta.notices
        .extend(dependents::find(&client, namespace, &used).await?.notices());
    let build = match connection {
        Connection::Repository => {
            credential::repository(Some(reference), Some(target.name.clone()))
        }
        Connection::Destination => credential::destination(reference),
    };
    Box::pin(plan.sealed(
        &secrets::api_resource(),
        Some(&registration.live),
        json!({}),
        build,
        meta,
    ))
    .await
}

pub(super) async fn remove(
    plan: &mut PlanReviewer,
    namespace: &str,
    connection: Connection,
    target: &GitOpsAdminTarget,
) -> Result<(), AppError> {
    let registration = registered(plan, namespace, connection, target).await?;
    let shown = connection.shown(&registration);
    let effect = match connection {
        Connection::Repository => format!(
            "Argo CD forgets repository {shown} and its credential. The repository itself does not change."
        ),
        Connection::Destination => format!(
            "Argo CD forgets cluster {shown} and its credential, and stops managing what it deployed there."
        ),
    };
    let meta = PlanItemMeta::new(PlanOperation::Delete, effect);
    let Some(mut meta) = changeable(plan, connection, &registration, meta) else {
        return Ok(());
    };
    let used = connection.used(&registration);
    let found = dependents::find(&plan.client(), namespace, &used).await?;
    if connection == Connection::Destination {
        if !found.can_delete() {
            meta.effect.push_str(" Those objects keep running.");
        }
        meta.notices.extend(found.departure());
    }
    meta.notices.extend(found.notices());
    Box::pin(plan.delete(&secrets::api_resource(), &registration.live, None, meta)).await
}

/// The exact Secret the user picked.
async fn registered(
    plan: &PlanReviewer,
    namespace: &str,
    connection: Connection,
    target: &GitOpsAdminTarget,
) -> Result<Registration, AppError> {
    validate_path_segment(&target.name, connection.noun())?;
    let registration = secrets::get(&plan.client(), namespace, &target.name).await?;
    if registration.live.metadata.uid.as_ref() != Some(&target.uid) {
        return Err(invalid(format!(
            "Another Secret replaced {}. Refresh the administration page.",
            target.name
        )));
    }
    if !connection.registers(&registration.secret_type) {
        return Err(invalid(format!(
            "Secret {} does not register a {} in Argo CD.",
            target.name,
            connection.noun()
        )));
    }
    Ok(registration)
}

/// Gives `meta` back when a direct change is allowed. Otherwise it adds the refused item.
fn changeable(
    plan: &mut PlanReviewer,
    connection: Connection,
    registration: &Registration,
    mut meta: PlanItemMeta,
) -> Option<PlanItemMeta> {
    let in_cluster = connection == Connection::Destination
        && (registration.name.as_deref() == Some(IN_CLUSTER)
            || registration.server.as_deref().is_some_and(is_in_cluster));
    let reason = if in_cluster {
        IN_CLUSTER_REASON.to_owned()
    } else if let Some(owner) = Owner::of(&registration.live.metadata, "", "Secret") {
        let reason = owner.reason();
        meta.managed_by = owner.object;
        reason
    } else {
        return Some(meta);
    };
    refuse(plan, object_ref(&registration.live), reason, meta);
    None
}

fn credential_notices(reference: &Reference) -> [String; 2] {
    [
        format!(
            "The credential comes from Secret {}. KubeCove reads it when you confirm and does not keep it.",
            reference.name()
        ),
        UNCHECKED_CREDENTIAL.into(),
    ]
}

// A template can appear between review and confirmation.
fn public_http_repository(namespace: String, url: String) -> SealedBuild {
    Box::new(move |client| {
        let (namespace, url) = (namespace.clone(), url.clone());
        Box::pin(async move {
            let templates = secrets::list(&client, &namespace, "repo-creds").await?;
            inherited(&templates, &url)?;
            Ok(SealedValues::new(BTreeMap::new()))
        })
    })
}

/// Argo CD gives a repository without a credential the one of the longest matching template.
fn inherited(templates: &[Registration], url: &str) -> Result<String, AppError> {
    let matched = templates
        .iter()
        .filter_map(|template| {
            let covered = template_length(template.url.as_deref()?, url)?;
            Some((covered, template.live.metadata.name.as_deref()?))
        })
        .max();
    match matched {
        None => Ok("Argo CD reads this repository without a credential.".into()),
        Some(_) if url.starts_with("http://") => Err(invalid(UNENCRYPTED)),
        Some((_, name)) => Ok(format!(
            "This registration has no credential of its own. Argo CD uses the credential template in Secret {name} for this address."
        )),
    }
}

fn already_registered(registration: &Registration, what: &str) -> String {
    format!(
        "{what} is already registered by Secret {}.",
        registration
            .live
            .metadata
            .name
            .as_deref()
            .unwrap_or_default()
    )
}

/// The Secret without its credential. Argo CD deletes it with the connection when the annotation
/// says that it may.
fn registration(namespace: &str, name: &str, secret_type: &str, values: &Value) -> Value {
    json!({
        "apiVersion": "v1",
        "kind": "Secret",
        "metadata": {
            "name": name,
            "namespace": namespace,
            "labels": { SECRET_TYPE: secret_type },
            "annotations": { "managed-by": "argocd.argoproj.io" },
        },
        "type": "Opaque",
        "stringData": values,
    })
}

fn planned(shape: &Value) -> PlanObjectRef {
    let text = |key: &str| {
        shape["metadata"][key]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    PlanObjectRef {
        api_version: "v1".into(),
        kind: "Secret".into(),
        namespace: Some(text("namespace")),
        name: text("name"),
    }
}

/// The same address gives the same name, so Kubernetes refuses a second registration of it.
fn secret_name(prefix: &str, address: &str) -> String {
    let digest: String = sha256_hex(address.as_bytes()).chars().take(10).collect();
    format!("{prefix}-{digest}")
}

fn required_name(name: &str) -> Result<&str, AppError> {
    let name = name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(invalid("Enter a name."));
    }
    Ok(name)
}

/// Never repeats the address in an error, because it can hold a password.
pub(super) fn check_repository(url: &str, repository_type: &str) -> Result<(), AppError> {
    let schemes: &[&str] = match repository_type {
        "git" => &["https", "http", "ssh"],
        "helm" => &["https", "http"],
        "oci" => &["oci"],
        _ => return Err(invalid("The repository type must be git, helm or oci.")),
    };
    check_address(url)?;
    let Some((scheme, rest)) = url.split_once("://") else {
        // `git@host:path`
        let ssh = repository_type == "git"
            && url.split_once(':').is_some_and(|(login, path)| {
                login
                    .split_once('@')
                    .is_some_and(|(user, host)| !user.is_empty() && !host.is_empty())
                    && !login.contains('/')
                    && !path.is_empty()
                    && !path.contains('@')
            });
        return if ssh {
            Ok(())
        } else {
            Err(invalid(format!(
                "The address must start with {}://.",
                schemes.join(":// or ")
            )))
        };
    };
    if !schemes.contains(&scheme) {
        return Err(invalid(format!(
            "The address must start with {}://.",
            schemes.join(":// or ")
        )));
    }
    let (user, host) = authority(rest);
    if host.is_empty() {
        return Err(invalid("The address has no host."));
    }
    if user.is_some_and(|user| scheme != "ssh" || user.contains(':')) {
        return Err(invalid(
            "Remove the user and password from the address. Pick a credential Secret instead.",
        ));
    }
    Ok(())
}

fn check_server(server: &str) -> Result<(), AppError> {
    check_address(server)?;
    let Some(rest) = server.strip_prefix("https://") else {
        return Err(invalid("The server address must start with https://."));
    };
    match authority(rest) {
        (None, host) if !host.is_empty() => Ok(()),
        (None, _) => Err(invalid("The address has no host.")),
        (Some(_), _) => Err(invalid(
            "Remove the user and password from the address. Pick a credential Secret instead.",
        )),
    }
}

fn check_address(url: &str) -> Result<(), AppError> {
    let unusable = |character: char| {
        character.is_whitespace() || character.is_control() || matches!(character, '?' | '#')
    };
    if url.is_empty() || url.contains(unusable) {
        return Err(invalid(
            "Enter an address without spaces, a query or a fragment.",
        ));
    }
    Ok(())
}

/// The user and the host of an address without its scheme.
fn authority(rest: &str) -> (Option<&str>, &str) {
    let authority = rest.split('/').next().unwrap_or_default();
    authority
        .rsplit_once('@')
        .map_or((None, authority), |(user, host)| (Some(user), host))
}

fn is_in_cluster(server: &str) -> bool {
    let server = server.trim().to_lowercase();
    let rest = server
        .split_once("://")
        .map_or(server.as_str(), |(_, rest)| rest);
    let host = authority(rest).1;
    let host = host.split(':').next().unwrap_or_default();
    matches!(
        host.trim_end_matches('.'),
        "kubernetes"
            | "kubernetes.default"
            | "kubernetes.default.svc"
            | "kubernetes.default.svc.cluster.local"
    )
}
