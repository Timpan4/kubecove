//! Flux objects as the trace reads them: exact references, conditions and evidence.
pub(super) use crate::commands::delivery::redact::without_credentials;
use crate::commands::delivery::{evidence, read_gap};
use crate::commands::gitops_crd::{find_discovered_api_resource, get_crd_object};
use crate::models::{
    AppError, DeliveryBasis, DeliveryEvidence, DeliveryGap, DeliveryGapReason, DeliveryObjectRef,
};
use kube::Client;
use kube::api::{Api, ApiResource, DynamicObject};
use kube::core::ObjectMeta;
use kubecove_kube::commands::discover_resources;
use kubecove_kube::commands::flux_catalog::FLUX_KINDS;
use kubecove_kube::commands::helpers::{list_params, validate_namespace};
use serde_json::Value;

const SOURCE_GROUP: &str = "source.toolkit.fluxcd.io";
/// source-watcher, an optional controller that composes artifacts from other sources.
pub(super) const GENERATOR_GROUP: &str = "source.extensions.fluxcd.io";

/// Objects read for one list.
const MAX_LISTED: u32 = 200;

/// The API group of a Flux kind the trace follows.
pub(super) fn group_of(kind: &str) -> Option<&'static str> {
    match kind {
        "ExternalArtifact" => return Some(SOURCE_GROUP),
        "ArtifactGenerator" => return Some(GENERATOR_GROUP),
        _ => {}
    }
    FLUX_KINDS
        .iter()
        .find(|(_, _, known, ..)| *known == kind)
        .map(|(group, ..)| *group)
}

/// Reads Flux objects at the versions the cluster serves.
pub(super) struct Reader<'a> {
    client: &'a Client,
    cluster: &'a str,
    resources: Vec<ApiResource>,
    unavailable: Vec<String>,
}

impl<'a> Reader<'a> {
    /// Discovers the group of `kind` and the source groups. An unavailable version is kept, because
    /// it only matters for the kinds it hides.
    pub(super) async fn discover(
        client: &'a Client,
        cluster: &'a str,
        kind: &str,
    ) -> Result<Self, AppError> {
        let mut groups = vec![SOURCE_GROUP, GENERATOR_GROUP];
        groups.extend(group_of(kind));
        Self::discover_groups(client, cluster, &groups).await
    }

    pub(super) async fn discover_groups(
        client: &'a Client,
        cluster: &'a str,
        groups: &[&str],
    ) -> Result<Self, AppError> {
        let discovered = discover_resources(client, groups).await?;
        Ok(Self {
            client,
            cluster,
            resources: discovered
                .resources
                .into_iter()
                .map(|(resource, _)| resource)
                .collect(),
            unavailable: discovered.unavailable_versions,
        })
    }

    fn resource(&self, kind: &str) -> Option<ApiResource> {
        find_discovered_api_resource(&self.resources, group_of(kind)?, kind)
    }

    /// A reference by name. Only [`Self::get`] adds a UID.
    pub(super) fn reference(&self, kind: &str, namespace: &str, name: &str) -> DeliveryObjectRef {
        DeliveryObjectRef {
            cluster: self.cluster.to_string(),
            api_version: self.resource(kind).map(|resource| resource.api_version),
            kind: kind.to_string(),
            namespace: Some(namespace.to_string()),
            name: name.to_string(),
            uid: None,
        }
    }

    /// Whether a failed discovery could hide `kind`.
    pub(super) fn hides(&self, kind: &str) -> bool {
        group_of(kind).is_some_and(|group| {
            self.unavailable.iter().any(|version| {
                version
                    .split_once('/')
                    .is_some_and(|(name, _)| name == group)
            })
        })
    }

    fn unserved(&self, reference: &DeliveryObjectRef) -> DeliveryGap {
        let state = if self.hides(&reference.kind) {
            "API discovery is unavailable for its group"
        } else {
            "this cluster does not serve that kind"
        };
        DeliveryGap {
            reason: DeliveryGapReason::Unavailable,
            message: format!("{} {}: {state}.", reference.kind, reference.name),
            object: Some(reference.clone()),
        }
    }

    /// Lists objects of `kind` in one namespace. The flag is true when the server has more.
    pub(super) async fn list(
        &self,
        kind: &str,
        namespace: &str,
        labels: Option<&str>,
    ) -> Result<Result<(Vec<FluxObject>, bool), DeliveryGap>, AppError> {
        let all = self.reference(kind, namespace, "*");
        let Some(resource) = self.resource(kind) else {
            return Ok(Err(self.unserved(&all)));
        };
        validate_namespace(Some(namespace))?;
        let mut params = list_params().limit(MAX_LISTED);
        if let Some(labels) = labels {
            params = params.labels(labels);
        }
        let api = Api::<DynamicObject>::namespaced_with(self.client.clone(), namespace, &resource);
        match api.list(&params).await {
            Ok(list) => Ok(Ok((
                list.items
                    .into_iter()
                    .map(|object| {
                        let name = object.metadata.name.clone().unwrap_or_default();
                        FluxObject::new(
                            &DeliveryObjectRef {
                                name,
                                ..all.clone()
                            },
                            object,
                        )
                    })
                    .collect(),
                list.metadata
                    .continue_
                    .is_some_and(|token| !token.is_empty()),
            ))),
            Err(error) => {
                let mut gap = read_gap(error.into(), all)?;
                gap.message = match gap.reason {
                    DeliveryGapReason::Denied => {
                        format!("You have no permission to list {kind} objects in {namespace}.")
                    }
                    _ => format!("The {kind} objects in {namespace} could not be listed."),
                };
                Ok(Err(gap))
            }
        }
    }

    /// Reads one object. The inner error is a gap in the evidence.
    pub(super) async fn get(
        &self,
        reference: &DeliveryObjectRef,
    ) -> Result<Result<FluxObject, DeliveryGap>, AppError> {
        let Some(resource) = self.resource(&reference.kind) else {
            return Ok(Err(self.unserved(reference)));
        };
        match get_crd_object(
            self.client.clone(),
            &resource,
            &reference.name,
            reference.namespace.as_deref(),
        )
        .await
        {
            Ok(object) => Ok(Ok(FluxObject::new(reference, object))),
            Err(error) => Ok(Err(read_gap(error, reference.clone())?)),
        }
    }
}

pub(super) struct FluxObject {
    pub(super) reference: DeliveryObjectRef,
    pub(super) metadata: ObjectMeta,
    pub(super) data: Value,
}

/// A status condition, with text that is safe to show.
pub(super) struct Condition {
    pub(super) kind: &'static str,
    pub(super) status: String,
    pub(super) reason: String,
    pub(super) message: String,
    pub(super) evidence: DeliveryEvidence,
    /// False when the controller wrote it for an older spec.
    pub(super) current: bool,
}

impl Condition {
    pub(super) fn is(&self, status: &str) -> bool {
        self.status == status
    }

    /// `reason: message`, or the one that is set.
    pub(super) fn text(&self) -> String {
        match (self.reason.as_str(), self.message.as_str()) {
            (reason, "") => reason.to_string(),
            ("", message) => message.to_string(),
            (reason, message) => format!("{reason}: {message}"),
        }
    }
}

impl FluxObject {
    pub(super) fn new(reference: &DeliveryObjectRef, object: DynamicObject) -> Self {
        Self {
            reference: DeliveryObjectRef {
                uid: object.metadata.uid.clone(),
                ..reference.clone()
            },
            metadata: object.metadata,
            data: object.data,
        }
    }

    pub(super) fn namespace(&self) -> &str {
        self.reference.namespace.as_deref().unwrap_or_default()
    }

    /// `Kind namespace/name`, exact enough to tell same-named objects apart.
    pub(super) fn title(&self) -> String {
        title(&self.reference)
    }

    pub(super) fn text(&self, pointer: &str) -> Option<&str> {
        text(&self.data, pointer)
    }

    /// Where a hold on this object is set. source-watcher uses an annotation.
    pub(super) fn suspended_by(&self) -> &'static str {
        if self.reference.kind == "ArtifactGenerator" {
            "metadata.annotations[\"source.extensions.fluxcd.io/reconcile\"]"
        } else {
            "spec.suspend"
        }
    }

    pub(super) fn suspended(&self) -> bool {
        if self.reference.kind == "ArtifactGenerator" {
            return self
                .metadata
                .annotations
                .as_ref()
                .and_then(|annotations| annotations.get("source.extensions.fluxcd.io/reconcile"))
                .is_some_and(|value| value.eq_ignore_ascii_case("disabled"));
        }
        self.data.pointer("/spec/suspend") == Some(&Value::Bool(true))
    }

    pub(super) fn generation(&self) -> i64 {
        self.metadata.generation.unwrap_or(0)
    }

    /// Whether the controller reports it finished with the current spec.
    pub(super) fn generation_observed(&self) -> bool {
        self.data
            .pointer("/status/observedGeneration")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            >= self.generation()
    }

    pub(super) fn condition(&self, kind: &'static str) -> Option<Condition> {
        let condition = self
            .data
            .pointer("/status/conditions")?
            .as_array()?
            .iter()
            .find(|condition| condition["type"] == kind)?;
        let text = |field: &str| {
            condition[field]
                .as_str()
                .map_or_default(without_credentials)
        };
        Some(Condition {
            kind,
            status: text("status"),
            reason: text("reason"),
            message: text("message").trim().to_string(),
            evidence: DeliveryEvidence {
                recorded_at: condition["lastTransitionTime"].as_str().map(str::to_string),
                ..self.reported(&format!("status.conditions[{kind}]"))
            },
            // Suspending an object changes its spec, and Flux leaves the conditions as they were.
            current: self.suspended()
                || condition["observedGeneration"]
                    .as_i64()
                    .is_none_or(|observed| observed >= self.generation()),
        })
    }

    pub(super) fn ready(&self) -> Option<Condition> {
        self.condition("Ready")
    }

    pub(super) fn reported(&self, field: &str) -> DeliveryEvidence {
        evidence(DeliveryBasis::ControllerReport, &self.reference, field)
    }

    pub(super) fn declared(&self, field: &str) -> DeliveryEvidence {
        evidence(DeliveryBasis::Declared, &self.reference, field)
    }
}

pub(super) fn title(reference: &DeliveryObjectRef) -> String {
    match &reference.namespace {
        Some(namespace) => format!("{} {namespace}/{}", reference.kind, reference.name),
        None => format!("{} {}", reference.kind, reference.name),
    }
}

/// A non-blank string at `pointer`.
pub(super) fn text<'a>(data: &'a Value, pointer: &str) -> Option<&'a str> {
    data.pointer(pointer)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
}
