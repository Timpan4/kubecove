//! `clusters.kubecove.io`: other clusters that people reach through this server (ADR 0056).
//! `KubeCove`'s own account reads each registration and the one Secret it names, verifies that
//! credential as it verifies its own, and publishes the result for sessions to impersonate
//! with. The credential never leaves this process except to the registered API server.

use super::{ControlClient, SelfCheck, SelfCheckError, bounded, build};
use crate::commands::{
    helpers::credential_mode::impersonation_context,
    identity::digest,
    kubecove_users::{USERS_GROUP, USERS_VERSION},
    remote_clusters::{self, Registration, RemoteCluster},
};
use crate::models::{AppError, AppErrorKind};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::{StreamExt, stream};
use k8s_openapi::api::core::v1::Secret;
use kube::{
    Client,
    api::{Api, ApiResource, DynamicObject, GroupVersionKind, ListParams},
    config::Kubeconfig,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

const KIND: &str = "Cluster";
const PLURAL: &str = "clusters";
/// A verified credential is checked again this often, as the server's own account is.
const CHECK_AGE: Duration = Duration::from_mins(10);
/// One slow cluster must not delay what the next refresh would revoke elsewhere.
const CHECK_TIMEOUT: Duration = Duration::from_secs(20);
/// Dead clusters wait side by side, so up to this many cost no more time than one.
const PARALLEL_CHECKS: usize = 64;

const CHECKING: &str = "KubeCove is still checking it. Try again in a moment.";
const REFUSED: &str = "its API server does not accept the credential, or the registration holds an invalid certificate or key.";
const NO_ANSWER: &str =
    "its API server did not answer, or its certificate does not match the registration.";

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Spec {
    server: String,
    certificate_authority: String,
    tls_server_name: Option<String>,
    credentials_secret: String,
    #[serde(default)]
    use_assigned_identity: bool,
}

impl Spec {
    /// The schema refuses the same. An older definition in the cluster may not.
    fn check(&self) -> Result<(), String> {
        let uri = self
            .server
            .parse::<http::Uri>()
            .map_err(|_| "spec.server is not a URL.".to_owned())?;
        let plain = uri
            .authority()
            .is_some_and(|authority| !authority.as_str().contains('@'))
            && uri.query().is_none()
            && !self.server.contains('#');
        if uri.scheme_str() != Some("https") || !plain {
            return Err(
                "spec.server must be an https:// URL without credentials, a query or a fragment."
                    .into(),
            );
        }
        if !self
            .certificate_authority
            .contains("-----BEGIN CERTIFICATE-----")
        {
            return Err("spec.certificateAuthority must be a PEM certificate.".into());
        }
        if self.credentials_secret.is_empty() {
            return Err("spec.credentialsSecret must name a Secret.".into());
        }
        Ok(())
    }
}

/// How `KubeCove` signs in to the registered cluster. Nothing else in the Secret is read, so
/// a kubeconfig, a plugin or a file path in it has no effect.
#[derive(Clone, PartialEq, Eq)]
enum Credential {
    Token(String),
    Certificate { chain: Vec<u8>, key: Vec<u8> },
}

impl Credential {
    fn from_secret(secret: &Secret) -> Result<Self, String> {
        let value = |key: &str| {
            secret
                .data
                .as_ref()
                .and_then(|data| data.get(key))
                .map(|value| value.0.clone())
                .filter(|value| !value.is_empty())
        };
        match (value("token"), value("tls.crt"), value("tls.key")) {
            (Some(token), None, None) => String::from_utf8(token)
                .ok()
                .map(|token| token.trim().to_owned())
                .filter(|token| {
                    !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_graphic())
                })
                .map(Self::Token)
                .ok_or_else(|| "the token in its credentials Secret is not valid.".to_owned()),
            (None, Some(chain), Some(key)) => Ok(Self::Certificate { chain, key }),
            _ => Err(
                "its credentials Secret must hold either `token`, or `tls.crt` and `tls.key`."
                    .into(),
            ),
        }
    }

    fn digest(&self) -> [u8; 32] {
        match self {
            Self::Token(token) => digest(b"remote-token", &[token.as_bytes()]),
            Self::Certificate { chain, key } => digest(b"remote-certificate", &[chain, key]),
        }
    }
}

struct Registered {
    registration: Registration,
    spec: Result<Spec, String>,
}

impl Registered {
    fn from_object(object: &DynamicObject) -> Option<Self> {
        let name = object.metadata.name.clone()?;
        let value = object.data.get("spec").cloned().unwrap_or_default();
        let uid = object.metadata.uid.clone().unwrap_or_default();
        let registration = Registration {
            name,
            digest: digest(
                b"cluster-registration",
                &[uid.as_bytes(), value.to_string().as_bytes()],
            ),
        };
        let spec = serde_json::from_value::<Spec>(value)
            .map_err(|_| "its registration has missing or unknown fields.".to_owned())
            .and_then(|spec| spec.check().map(|()| spec))
            .and_then(|spec| {
                if impersonation_context() == Some(registration.name.as_str()) {
                    Err("it has the name of KubeCove's own cluster. Choose another one.".to_owned())
                } else {
                    Ok(spec)
                }
            });
        Some(Self { registration, spec })
    }
}

/// The only connection a registration can describe: one server, one authority, one credential.
fn kubeconfig(name: &str, spec: &Spec, credential: &Credential) -> Result<Kubeconfig, String> {
    let mut cluster = Map::new();
    cluster.insert("server".into(), json!(spec.server));
    cluster.insert(
        "certificate-authority-data".into(),
        json!(STANDARD.encode(&spec.certificate_authority)),
    );
    if let Some(server_name) = &spec.tls_server_name {
        cluster.insert("tls-server-name".into(), json!(server_name));
    }
    let user = match credential {
        Credential::Token(token) => json!({ "token": token }),
        Credential::Certificate { chain, key } => json!({
            "client-certificate-data": STANDARD.encode(chain),
            "client-key-data": STANDARD.encode(key),
        }),
    };
    serde_json::from_value(json!({
        "apiVersion": "v1",
        "kind": "Config",
        "clusters": [{ "name": name, "cluster": Value::Object(cluster) }],
        "users": [{ "name": "kubecove", "user": user }],
        "contexts": [{ "name": name, "context": { "cluster": name, "user": "kubecove" } }],
        "current-context": name,
    }))
    .map_err(|_| "its registration cannot be used.".to_owned())
}

struct Known {
    spec: Result<Spec, String>,
    cluster: Arc<RemoteCluster>,
    /// When its credential last passed the check.
    verified: Option<Instant>,
    reported: Option<String>,
}

/// Something about one registration that the operator should know.
#[derive(Debug, PartialEq, Eq)]
pub struct ClusterReport {
    pub name: String,
    /// `None` when the cluster became available.
    pub problem: Option<String>,
}

/// What one refresh found.
#[derive(Debug, Default)]
pub struct ClusterRefresh {
    /// Whether a session may use a registration that is gone, changed or no longer safe.
    pub changed: bool,
    pub reports: Vec<ClusterReport>,
}

/// Why the cluster must not be used, or `None` if it did not answer.
fn refusal(error: SelfCheckError) -> Option<String> {
    match error {
        SelfCheckError::Violation(problem) => Some(problem),
        SelfCheckError::Unavailable(error) => matches!(
            error.kind,
            AppErrorKind::Forbidden
                | AppErrorKind::CredentialUnavailable
                | AppErrorKind::Kubeconfig
        )
        .then(|| REFUSED.to_owned()),
    }
}

/// Follows the registrations. One per process, because it owns the published clusters.
pub struct ClusterRegistrar {
    client: Client,
    namespace: String,
    check: SelfCheck,
    known: BTreeMap<String, Known>,
}

impl ClusterRegistrar {
    /// `check` is the check that the server's own account passes.
    pub fn new(control: &ControlClient, check: SelfCheck) -> Self {
        Self {
            client: control.client.clone(),
            namespace: control.namespace.clone(),
            check: SelfCheck {
                registered: true,
                ..check
            },
            known: BTreeMap::new(),
        }
    }

    /// Reads the registrations and withdraws those that are gone or changed. Call
    /// [`Self::verify`] next. After an error the published clusters stay as they are.
    pub async fn refresh(&mut self) -> Result<ClusterRefresh, AppError> {
        let registered = self.list().await?;
        let mut result = ClusterRefresh::default();
        let mut next = BTreeMap::new();
        for Registered { registration, spec } in registered {
            let name = registration.name.clone();
            let known = self.known.remove(&name);
            if let Some(known) = known {
                if *known.cluster.registration() == registration {
                    next.insert(name, known);
                    continue;
                }
                result.changed = true;
            }
            let problem = spec.as_ref().err().cloned();
            let reason = problem.clone().unwrap_or_else(|| CHECKING.to_owned());
            result
                .reports
                .extend(problem.clone().map(|problem| ClusterReport {
                    name: name.clone(),
                    problem: Some(problem),
                }));
            let cluster = RemoteCluster::new(registration, false, [0; 32], Err(reason));
            next.insert(
                name,
                Known {
                    spec,
                    cluster: Arc::new(cluster),
                    verified: None,
                    reported: problem,
                },
            );
        }
        result.changed |= !self.known.is_empty();
        self.known = next;
        self.publish();
        Ok(result)
    }

    /// Reads the credentials and checks those that are new, changed or due.
    pub async fn verify(&mut self) -> ClusterRefresh {
        // Owned names and handles, so that the future can move between threads.
        let known = self
            .known
            .iter()
            .map(|(name, known)| {
                (
                    name.clone(),
                    known.spec.clone(),
                    Arc::clone(&known.cluster),
                    known.verified,
                )
            })
            .collect::<Vec<_>>();
        let this = &*self;
        let outcomes = stream::iter(known)
            .map(|(name, spec, cluster, verified)| async move {
                // An invalid registration was already refused.
                let outcome = match spec {
                    Ok(spec) => this.verify_one(&spec, &cluster, verified).await,
                    Err(_) => None,
                };
                (name, outcome)
            })
            .buffer_unordered(PARALLEL_CHECKS)
            .collect::<Vec<_>>()
            .await;
        let mut result = ClusterRefresh::default();
        for (name, outcome) in outcomes {
            let (Some(known), Some((cluster, problem))) = (self.known.get_mut(&name), outcome)
            else {
                continue;
            };
            result.changed |= known.cluster.is_available() && !cluster.is_available();
            if known.reported != problem || !known.cluster.is_available() && problem.is_none() {
                result.reports.push(ClusterReport {
                    name,
                    problem: problem.clone(),
                });
            }
            known.verified = cluster.is_available().then(Instant::now);
            known.cluster = Arc::new(cluster);
            known.reported = problem;
        }
        self.publish();
        result
    }

    fn publish(&self) {
        remote_clusters::publish(
            self.known
                .iter()
                .map(|(name, known)| (name.clone(), Arc::clone(&known.cluster)))
                .collect(),
        );
    }

    async fn list(&self) -> Result<Vec<Registered>, AppError> {
        let resource = ApiResource::from_gvk_with_plural(
            &GroupVersionKind::gvk(USERS_GROUP, USERS_VERSION, KIND),
            PLURAL,
        );
        let api =
            Api::<DynamicObject>::namespaced_with(self.client.clone(), &self.namespace, &resource);
        let list = bounded(api.list(&ListParams::default())).await?;
        Ok(list
            .items
            .iter()
            .filter_map(Registered::from_object)
            .collect())
    }

    /// The cluster to publish and its problem, or `None` to keep what is published.
    async fn verify_one(
        &self,
        spec: &Spec,
        published: &RemoteCluster,
        verified: Option<Instant>,
    ) -> Option<(RemoteCluster, Option<String>)> {
        let registration = published.registration();
        let refused = |credential, problem: String| {
            let cluster = RemoteCluster::new(
                registration.clone(),
                false,
                credential,
                Err(problem.clone()),
            );
            Some((cluster, Some(problem)))
        };
        let secrets = Api::<Secret>::namespaced(self.client.clone(), &self.namespace);
        let secret = match bounded(secrets.get(&spec.credentials_secret)).await {
            Ok(secret) => secret,
            Err(error)
                if matches!(error.kind, AppErrorKind::NotFound | AppErrorKind::Forbidden) =>
            {
                return refused(
                    [0; 32],
                    format!(
                        "KubeCove cannot read its credentials Secret {}. Create it, and list it in registeredClusters.credentialSecrets.",
                        spec.credentials_secret
                    ),
                );
            }
            // Kubernetes did not answer, so nothing is known.
            Err(_) => return None,
        };
        let credential = match Credential::from_secret(&secret) {
            Ok(credential) => credential,
            Err(problem) => return refused([0; 32], problem),
        };
        let id = credential.digest();
        let same = published.is_available() && *published.credential() == id;
        if same && verified.is_some_and(|verified| verified.elapsed() < CHECK_AGE) {
            return None;
        }
        let kubeconfig = match kubeconfig(&registration.name, spec, &credential) {
            Ok(kubeconfig) => kubeconfig,
            Err(problem) => return refused(id, problem),
        };
        let checked = tokio::time::timeout(
            CHECK_TIMEOUT,
            self.check_remote(&registration.name, kubeconfig.clone()),
        )
        .await;
        match checked {
            Ok(Ok(())) => {
                let cluster = RemoteCluster::new(
                    registration.clone(),
                    spec.use_assigned_identity,
                    id,
                    Ok(kubeconfig),
                );
                Some((cluster, None))
            }
            Ok(Err(error)) => match refusal(error) {
                Some(problem) => refused(id, problem),
                // The last check still holds for the same credential.
                None if same => None,
                None => refused(id, NO_ANSWER.into()),
            },
            Err(_) if same => None,
            Err(_) => refused(id, NO_ANSWER.into()),
        }
    }

    async fn check_remote(&self, name: &str, kubeconfig: Kubeconfig) -> Result<(), SelfCheckError> {
        let config = remote_clusters::config(kubeconfig, name)
            .await
            .map_err(|error| {
                SelfCheckError::Unavailable(AppError::new(error.message, AppErrorKind::Kubeconfig))
            })?;
        let client = build(config.clone(), None).map_err(|error| {
            SelfCheckError::Unavailable(AppError::new(error.message, AppErrorKind::Kubeconfig))
        })?;
        ControlClient {
            client,
            config,
            namespace: "default".to_owned(),
            context: name.to_owned(),
        }
        .self_check(&self.check)
        .await
    }
}

#[cfg(test)]
#[path = "clusters_tests.rs"]
mod tests;
