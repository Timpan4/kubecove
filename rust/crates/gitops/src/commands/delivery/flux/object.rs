//! Flux objects as the trace reads them: exact references, conditions and evidence.
pub(super) use crate::commands::delivery::redact::without_credentials;
use crate::commands::delivery::{evidence, read_gap, redact};
use crate::commands::gitops_crd::{find_discovered_api_resource, get_crd_object};
use crate::commands::json::at;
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
use std::borrow::Cow;
use std::fmt;

const SOURCE_GROUP: &str = "source.toolkit.fluxcd.io";
/// source-watcher, an optional controller that composes artifacts from other sources.
pub(in crate::commands::delivery) const GENERATOR_GROUP: &str = "source.extensions.fluxcd.io";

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
pub(in crate::commands::delivery) struct Reader<'a> {
    client: &'a Client,
    cluster: &'a str,
    resources: Vec<ApiResource>,
    unavailable: Vec<String>,
}

impl<'a> Reader<'a> {
    /// Discovers the group of `kind` and the source groups. An unavailable version is kept, because
    /// it only matters for the kinds it hides.
    pub(in crate::commands::delivery) async fn discover(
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
    pub(in crate::commands::delivery) fn reference(
        &self,
        kind: &str,
        namespace: &str,
        name: &str,
    ) -> DeliveryObjectRef {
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
    ) -> Result<Result<(Vec<FluxObject<'static>>, bool), DeliveryGap>, AppError> {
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
    pub(in crate::commands::delivery) async fn get(
        &self,
        reference: &DeliveryObjectRef,
    ) -> Result<Result<FluxObject<'static>, DeliveryGap>, AppError> {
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

/// Owned after a read of its own, borrowed from the row of a list.
pub(in crate::commands::delivery) struct FluxObject<'a> {
    pub(in crate::commands::delivery) reference: DeliveryObjectRef,
    pub(in crate::commands::delivery) metadata: Cow<'a, ObjectMeta>,
    pub(in crate::commands::delivery) data: Cow<'a, Value>,
    suspended: bool,
    generation_observed: bool,
}

/// A status condition, with text that is safe to show.
#[derive(Clone)]
pub(in crate::commands::delivery) struct Condition<'a> {
    pub(in crate::commands::delivery) kind: &'static str,
    pub(in crate::commands::delivery) status: Cow<'a, str>,
    pub(in crate::commands::delivery) reason: Cow<'a, str>,
    pub(in crate::commands::delivery) message: Cow<'a, str>,
    /// When the status last changed.
    pub(in crate::commands::delivery) recorded_at: Option<&'a str>,
    /// False when the controller wrote it for an older spec.
    pub(in crate::commands::delivery) current: bool,
    observed: Option<i64>,
    object: &'a FluxObject<'a>,
}

/// `reason: message`, or the one that is set.
impl fmt::Display for Condition<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.reason)?;
        if !self.reason.is_empty() && !self.message.is_empty() {
            formatter.write_str(": ")?;
        }
        formatter.write_str(&self.message)
    }
}

impl Condition<'_> {
    pub(in crate::commands::delivery) fn is(&self, status: &str) -> bool {
        self.status == status
    }

    pub(in crate::commands::delivery) fn text(&self) -> String {
        self.to_string()
    }

    /// `what: reason: message`, in one allocation.
    pub(in crate::commands::delivery) fn after(&self, what: &str) -> String {
        let between = if self.reason.is_empty() || self.message.is_empty() {
            ""
        } else {
            ": "
        };
        [what, ": ", &self.reason, between, &self.message].concat()
    }

    /// Whether it covers the current spec, or `None` when nothing says so. Flux marks the
    /// generation of a suspended object observed without reconciling it, so only the condition's
    /// own generation counts there.
    pub(in crate::commands::delivery) fn covers_spec(&self) -> Option<bool> {
        match self.observed {
            Some(generation) => Some(generation >= self.object.generation()),
            None if self.object.suspended() => None,
            None => Some(self.object.generation_observed()),
        }
    }

    pub(in crate::commands::delivery) fn evidence(&self) -> DeliveryEvidence {
        DeliveryEvidence {
            recorded_at: self.recorded_at.map(str::to_string),
            ..self
                .object
                .reported(&format!("status.conditions[{}]", self.kind))
        }
    }
}

impl<'a> FluxObject<'a> {
    pub(in crate::commands::delivery) fn new(
        reference: &DeliveryObjectRef,
        object: DynamicObject,
    ) -> Self {
        let reference = DeliveryObjectRef {
            uid: object.metadata.uid.clone(),
            ..reference.clone()
        };
        Self::read(
            reference,
            Cow::Owned(object.metadata),
            Cow::Owned(object.data),
        )
    }

    /// `reference` must carry the UID of `object`.
    pub(super) fn listed(reference: DeliveryObjectRef, object: &'a DynamicObject) -> Self {
        Self::read(
            reference,
            Cow::Borrowed(&object.metadata),
            Cow::Borrowed(&object.data),
        )
    }

    fn read(
        reference: DeliveryObjectRef,
        metadata: Cow<'a, ObjectMeta>,
        data: Cow<'a, Value>,
    ) -> Self {
        let suspended = if reference.kind == "ArtifactGenerator" {
            metadata
                .annotations
                .as_ref()
                .and_then(|annotations| annotations.get("source.extensions.fluxcd.io/reconcile"))
                .is_some_and(|value| value.eq_ignore_ascii_case("disabled"))
        } else {
            at(&data, "/spec/suspend") == Some(&Value::Bool(true))
        };
        let generation_observed = at(&data, "/status/observedGeneration")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            >= metadata.generation.unwrap_or(0);
        Self {
            reference,
            metadata,
            data,
            suspended,
            generation_observed,
        }
    }

    pub(in crate::commands::delivery) fn namespace(&self) -> &str {
        self.reference.namespace.as_deref().unwrap_or_default()
    }

    /// `Kind namespace/name`, exact enough to tell same-named objects apart.
    pub(in crate::commands::delivery) fn title(&self) -> String {
        title(&self.reference)
    }

    pub(in crate::commands::delivery) fn text(&self, pointer: &str) -> Option<&str> {
        text(&self.data, pointer)
    }

    /// Where a hold on this object is set. source-watcher uses an annotation.
    pub(in crate::commands::delivery) fn suspended_by(&self) -> &'static str {
        if self.reference.kind == "ArtifactGenerator" {
            "metadata.annotations[\"source.extensions.fluxcd.io/reconcile\"]"
        } else {
            "spec.suspend"
        }
    }

    pub(in crate::commands::delivery) fn suspended(&self) -> bool {
        self.suspended
    }

    pub(in crate::commands::delivery) fn generation(&self) -> i64 {
        self.metadata.generation.unwrap_or(0)
    }

    /// Whether the controller reports it finished with the current spec.
    pub(in crate::commands::delivery) fn generation_observed(&self) -> bool {
        self.generation_observed
    }

    pub(in crate::commands::delivery) fn condition(
        &self,
        kind: &'static str,
    ) -> Option<Condition<'_>> {
        let condition = at(&self.data, "/status/conditions")?
            .as_array()?
            .iter()
            .filter_map(Value::as_object)
            .find(|condition| condition.get("type").and_then(Value::as_str) == Some(kind))?;
        let value = |field: &str| condition.get(field)?.as_str();
        let text = |field: &str| value(field).map_or(Cow::Borrowed(""), redact::safe);
        let observed = condition.get("observedGeneration").and_then(Value::as_i64);
        Some(Condition {
            kind,
            status: text("status"),
            reason: text("reason"),
            message: match text("message") {
                Cow::Borrowed(message) => Cow::Borrowed(message.trim()),
                Cow::Owned(message) => Cow::Owned(message.trim().to_string()),
            },
            recorded_at: value("lastTransitionTime"),
            observed,
            object: self,
            // Suspending an object changes its spec, and Flux leaves the conditions as they were.
            current: self.suspended()
                || observed.is_none_or(|observed| observed >= self.generation()),
        })
    }

    /// Whether the status is a result of the current spec. While suspended, only the Ready report
    /// can say so.
    pub(in crate::commands::delivery) fn reconciled(&self) -> bool {
        self.generation_observed()
            && self
                .ready()
                .and_then(|ready| ready.covers_spec())
                .unwrap_or(!self.suspended())
    }

    pub(in crate::commands::delivery) fn ready(&self) -> Option<Condition<'_>> {
        self.condition("Ready")
    }

    pub(in crate::commands::delivery) fn reported(&self, field: &str) -> DeliveryEvidence {
        evidence(DeliveryBasis::ControllerReport, &self.reference, field)
    }

    pub(in crate::commands::delivery) fn declared(&self, field: &str) -> DeliveryEvidence {
        evidence(DeliveryBasis::Declared, &self.reference, field)
    }
}

pub(in crate::commands::delivery) fn title(reference: &DeliveryObjectRef) -> String {
    match &reference.namespace {
        Some(namespace) => [&reference.kind, " ", namespace, "/", &reference.name].concat(),
        None => [&reference.kind, " ", &reference.name].concat(),
    }
}

/// A non-blank string at `pointer`.
pub(in crate::commands::delivery) fn text<'a>(data: &'a Value, pointer: &str) -> Option<&'a str> {
    at(data, pointer)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
}
