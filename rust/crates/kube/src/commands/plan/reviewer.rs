//! Builds a Plan item by item. Every item passes the permission check and the server dry run here,
//! and nothing is written.

use super::{
    PlanReviewStore, ReviewedItem, ReviewedPlan,
    checks::{
        MAX_PLAN_ITEMS, bind_identity, create_refusal, dry_run_refusal, identity, is_secret,
        name_managers, too_many_items, types_of, uid, validate_write,
    },
    object_ref,
    ownership::{OtherOwners, kept_by_create},
    sealed::{Sealed, SealedBuild, registration},
    write::{Change, Permission, Write, clean_value},
};
use crate::commands::{
    ClusterAccess, ConnectionFingerprint, address_secrets,
    builtin_kinds::{BuiltinKind, builtin_kind, manifest_can_apply, manifest_can_create},
    helpers::{
        normalize_k8s_yaml_value, resource_json_value, serialize_json_value_document, sha256_hex,
        write_outcome::status_code,
    },
};
use crate::models::{
    AppError, AppErrorKind, NodeDrainOptions, PlanFailurePolicy, PlanItem, PlanItemOrigin,
    PlanItemReviewState, PlanKind, PlanObjectRef, PlanOperation, PlanPreview, YamlEncoding,
    YamlViewMode, kube_error_kind,
};
use futures_util::future::BoxFuture;
use kube::{
    Client,
    api::{ApiResource, DynamicObject, PropagationPolicy},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

const DEFAULT_POD_TIMEOUT_SECONDS: u32 = 300;
const MAX_POD_TIMEOUT_SECONDS: u32 = 3600;
/// What Kubernetes gives a Pod that sets no period of its own.
const DEFAULT_GRACE_PERIOD_SECONDS: i64 = 30;

const SECRET_NOT_SHOWN: &str = "Secret values are not shown.";

/// What the domain knows about an item beside the write itself.
#[derive(Debug, Clone)]
pub struct PlanItemMeta {
    pub operation: PlanOperation,
    /// What confirming does to this object.
    pub effect: String,
    pub notices: Vec<String>,
    pub origin: Option<PlanItemOrigin>,
    /// When absent, the engine names the Argo CD, Flux or controlling owner of the live object.
    pub managed_by: Option<PlanObjectRef>,
    pub partial_reason: Option<String>,
    /// No later item starts when this one fails, also under `PlanFailurePolicy::Continue`.
    pub required: bool,
}

/// Runs once in [`super::start_plan`] with the client for confirmed operations, before the first
/// write. `Err` ends the start, so there is no run.
pub type PlanGuard = Box<dyn Fn(Client) -> BoxFuture<'static, Result<(), AppError>> + Send + Sync>;

impl PlanItemMeta {
    /// A cordon is required: without it, evicted Pods can come back to the Node.
    pub fn new(operation: PlanOperation, effect: impl Into<String>) -> Self {
        Self {
            operation,
            effect: effect.into(),
            notices: Vec::new(),
            origin: None,
            managed_by: None,
            partial_reason: None,
            required: operation == PlanOperation::Cordon,
        }
    }
}

type ObjectKey = (String, String, Option<String>, String);

/// One Plan under review, bound to one kubeconfig source, context and connection fingerprint.
/// The order of calls is the order of execution.
pub struct PlanReviewer {
    review_id: String,
    cluster_context: String,
    kubeconfig_env_var: Option<String>,
    source_key: String,
    connection_fingerprint: ConnectionFingerprint,
    client: Client,
    kind: PlanKind,
    on_failure: PlanFailurePolicy,
    encoding: YamlEncoding,
    items: Vec<(PlanItem, Option<Write>)>,
    /// Positions of items that later items need.
    required: HashSet<usize>,
    guard: Option<PlanGuard>,
    notices: Vec<String>,
    blocked_reason: Option<String>,
    /// Every object an item changes, with that item's position. One Plan changes an object once.
    reviewed: HashMap<ObjectKey, usize>,
    /// Namespaces that an earlier item creates. The server cannot check objects in them yet.
    planned_namespaces: HashMap<String, usize>,
}

impl PlanReviewer {
    /// Starts a review and drops the pending one of this session.
    pub async fn begin(
        reviews: &PlanReviewStore,
        cluster_context: &str,
        kubeconfig_env_var: Option<&str>,
        kind: PlanKind,
        on_failure: PlanFailurePolicy,
        encoding: YamlEncoding,
    ) -> Result<Self, AppError> {
        if cluster_context.trim().is_empty() {
            return Err(AppError::new(
                "A Plan needs a cluster context.",
                AppErrorKind::Validation,
            ));
        }
        let review_id = reviews.begin()?;
        let access = ClusterAccess::resolve(kubeconfig_env_var)?;
        let source_key = access.source_key().to_owned();
        let (client, connection_fingerprint) = access.preview_client_bound(cluster_context).await?;
        Ok(Self {
            review_id,
            cluster_context: cluster_context.to_owned(),
            kubeconfig_env_var: kubeconfig_env_var.map(str::to_owned),
            source_key,
            connection_fingerprint,
            client,
            kind,
            on_failure,
            encoding,
            items: Vec::new(),
            required: HashSet::new(),
            guard: None,
            notices: Vec::new(),
            blocked_reason: None,
            reviewed: HashMap::new(),
            planned_namespaces: HashMap::new(),
        })
    }

    /// For the reads that the domain needs.
    pub fn client(&self) -> Client {
        self.client.clone()
    }

    pub fn cluster_context(&self) -> &str {
        &self.cluster_context
    }

    pub async fn create(
        &mut self,
        resource: &ApiResource,
        namespaced: bool,
        mut object: DynamicObject,
        meta: PlanItemMeta,
    ) -> Result<(), AppError> {
        object.types = Some(types_of(resource));
        let item = self.item(object_ref(&object), meta);
        if let Some(reason) = create_refusal(&object, namespaced) {
            return self.refuse(item, PlanItemReviewState::Blocked, reason);
        }
        let write = Write {
            resource: resource.clone(),
            namespace: object.metadata.namespace.clone(),
            name: item.target.name.clone(),
            change: Change::Create {
                object: Box::new(object),
                after: None,
            },
        };
        let namespace_index = write
            .namespace
            .as_ref()
            .and_then(|namespace| self.planned_namespaces.get(namespace).copied());
        let creates_namespace = resource.group.is_empty() && resource.plural == "namespaces";
        let name = write.name.clone();

        if let Some(index) = namespace_index {
            // A dry run would only say that the namespace is missing.
            let Some((mut item, write)) = self.check(item, write).await? else {
                return Ok(());
            };
            if let Change::Create { object, .. } = &write.change {
                let after = clean_value(object)?;
                item.after_yaml = Some(self.document(&item.target, &after, None)?);
            }
            item.partial_reason.get_or_insert_with(|| {
                "An earlier item creates the namespace, so the server could not check this object yet. It is checked right before it is created.".into()
            });
            self.required.insert(index);
            return self.push(item, Some(write));
        }
        let ready = self.dry_run(item, write, None).await?;
        if ready && creates_namespace {
            self.planned_namespaces.insert(name, self.items.len() - 1);
        }
        Ok(())
    }

    /// Sends a merge patch bound to the UID and resourceVersion of `live`.
    pub async fn patch(
        &mut self,
        resource: &ApiResource,
        live: &DynamicObject,
        mut patch: Value,
        meta: PlanItemMeta,
    ) -> Result<(), AppError> {
        let identity = identity(live)?;
        bind_identity(&mut patch, &identity)?;
        let change = Change::Patch {
            identity,
            patch,
            after: Value::Null,
        };
        self.change_live(resource, live, change, meta).await
    }

    /// Server-side apply as field manager `kubecove`, which never creates the object. It is forced
    /// only to take fields that `KubeCove` itself set with a create or patch.
    pub async fn apply(
        &mut self,
        resource: &ApiResource,
        live: &DynamicObject,
        mut desired: DynamicObject,
        meta: PlanItemMeta,
    ) -> Result<(), AppError> {
        let identity = identity(live)?;
        desired.types = Some(types_of(resource));
        desired.metadata.name.clone_from(&live.metadata.name);
        desired
            .metadata
            .namespace
            .clone_from(&live.metadata.namespace);
        let mut manifest = resource_json_value(&desired)?;
        normalize_k8s_yaml_value(&mut manifest, YamlViewMode::ApplyClean);
        bind_identity(&mut manifest, &identity)?;
        let change = Change::Apply {
            identity,
            manifest,
            after: Value::Null,
            forced: None,
        };
        self.change_live(resource, live, change, meta).await
    }

    /// Refuses every Secret, except one that registers an Argo CD repository or cluster in a Plan
    /// of kind [`PlanKind::GitOpsAdministration`].
    pub async fn delete(
        &mut self,
        resource: &ApiResource,
        live: &DynamicObject,
        propagation: Option<PropagationPolicy>,
        mut meta: PlanItemMeta,
    ) -> Result<(), AppError> {
        let registration = registration(&live.metadata)
            .filter(|_| self.kind == PlanKind::GitOpsAdministration && is_secret(resource))
            .map(str::to_owned);
        if registration.is_some() {
            meta.partial_reason = Some(SECRET_NOT_SHOWN.into());
        }
        let change = Change::Delete {
            identity: identity(live)?,
            propagation,
            registration,
        };
        self.change_live(resource, live, change, meta).await
    }

    /// Binds the UID only, because the resourceVersion of a Pod changes with every status update.
    pub async fn evict(
        &mut self,
        pod: &DynamicObject,
        options: &NodeDrainOptions,
        mut meta: PlanItemMeta,
    ) -> Result<(), AppError> {
        let resource = builtin_kind("Pod")
            .map(BuiltinKind::api_resource)
            .ok_or_else(|| AppError::new("Pod is not a known kind", AppErrorKind::Internal))?;
        let grace_period_seconds = options
            .grace_period_seconds
            .map(u32::try_from)
            .transpose()
            .map_err(|_| {
                AppError::new(
                    "The grace period must be zero or more seconds.",
                    AppErrorKind::Validation,
                )
            })?;
        let timeout = options
            .pod_timeout_seconds
            .unwrap_or(DEFAULT_POD_TIMEOUT_SECONDS);
        if !(1..=MAX_POD_TIMEOUT_SECONDS).contains(&timeout) {
            return Err(AppError::new(
                format!("The Pod timeout must be 1 to {MAX_POD_TIMEOUT_SECONDS} seconds."),
                AppErrorKind::Validation,
            ));
        }
        let grace = options.grace_period_seconds.unwrap_or_else(|| {
            pod.data
                .pointer("/spec/terminationGracePeriodSeconds")
                .and_then(Value::as_i64)
                .unwrap_or(DEFAULT_GRACE_PERIOD_SECONDS)
        });
        if grace >= i64::from(timeout) {
            meta.notices.push(format!(
                "This Pod may take {grace} seconds to stop. KubeCove waits {timeout} seconds and then stops the Plan."
            ));
        }
        let change = Change::Evict {
            uid: uid(pod)?,
            grace_period_seconds,
            pod_timeout: Duration::from_secs(timeout.into()),
        };
        self.change_live(&resource, pod, change, meta).await
    }

    /// The only way a Plan creates or changes a Secret, and only for [`PlanKind::GitOpsAdministration`].
    ///
    /// `shape` is everything that is sent except the credential: a whole Secret when `live` is
    /// `None`, otherwise a merge patch. The server checks it without the credential, so the
    /// Secret's `type` must allow that. `build` reads the credential inside the confirmed write
    /// and has to refuse when its source is not the reviewed one.
    pub async fn sealed(
        &mut self,
        resource: &ApiResource,
        live: Option<&DynamicObject>,
        mut shape: Value,
        build: SealedBuild,
        mut meta: PlanItemMeta,
    ) -> Result<(), AppError> {
        let internal = |message: &str| AppError::new(message, AppErrorKind::Internal);
        if self.kind != PlanKind::GitOpsAdministration
            || !resource.group.is_empty()
            || resource.plural != "secrets"
        {
            return Err(internal("This Plan cannot write a Secret."));
        }
        meta.partial_reason = Some(SECRET_NOT_SHOWN.into());
        let identity = live.map(identity).transpose()?;
        if let Some(identity) = &identity {
            bind_identity(&mut shape, identity)?;
        } else {
            let root = shape
                .as_object_mut()
                .ok_or_else(|| internal("The Secret is not an object."))?;
            root.insert("apiVersion".into(), json!(resource.api_version));
            root.insert("kind".into(), json!(resource.kind));
        }
        let sealed = |shape| {
            Change::Sealed(Sealed {
                identity,
                shape,
                build,
                after: Value::Null,
            })
        };
        if let Some(live) = live {
            return self.change_live(resource, live, sealed(shape), meta).await;
        }
        let object: DynamicObject = serde_json::from_value(shape.clone())
            .map_err(|_| internal("The Secret metadata is not valid."))?;
        let item = self.item(object_ref(&object), meta);
        if let Some(reason) = create_refusal(&object, true) {
            return self.refuse(item, PlanItemReviewState::Blocked, reason);
        }
        let write = Write {
            resource: resource.clone(),
            namespace: object.metadata.namespace,
            name: item.target.name.clone(),
            change: sealed(shape),
        };
        self.dry_run(item, write, None).await?;
        Ok(())
    }

    /// Adds an item that is never sent. `Ready` is not possible here and becomes `Unavailable`.
    pub fn note(
        &mut self,
        target: PlanObjectRef,
        state: PlanItemReviewState,
        reason: String,
        meta: PlanItemMeta,
    ) {
        let mut item = self.item(target, meta);
        item.review = match state {
            PlanItemReviewState::Ready => PlanItemReviewState::Unavailable,
            state => state,
        };
        item.reason = Some(reason);
        self.items.push((item, None));
    }

    /// Checks something that no single item covers, such as a changed set of targets.
    pub fn guard(&mut self, guard: PlanGuard) {
        self.guard = Some(guard);
    }

    /// Adds a sentence about the whole Plan.
    pub fn notice(&mut self, text: String) {
        self.notices.push(text);
    }

    /// Nothing can be confirmed. The first reason is the one that is shown.
    pub fn block(&mut self, reason: String) {
        self.blocked_reason.get_or_insert(reason);
    }

    /// Stores the review and returns what the user confirms. `input` is the normalized request.
    pub fn complete(
        mut self,
        reviews: &PlanReviewStore,
        input: &[u8],
    ) -> Result<PlanPreview, AppError> {
        if self.items.len() > MAX_PLAN_ITEMS {
            reviews.discard(&self.review_id);
            return Err(too_many_items());
        }
        let input_digest = self.digest(input)?;
        let blocked_reason = self.blocked_reason.take().or_else(|| self.unconfirmable());
        let (items, writes): (Vec<_>, Vec<_>) = self.items.into_iter().unzip();
        let review_id = if blocked_reason.is_some() {
            reviews.discard(&self.review_id);
            None
        } else {
            let reviewed = items
                .iter()
                .zip(writes)
                .enumerate()
                .map(|(index, (item, write))| ReviewedItem {
                    id: item.id.clone(),
                    operation: item.operation,
                    target: item.target.clone(),
                    review: item.review,
                    reason: item.reason.clone(),
                    required: self.required.contains(&index),
                    write,
                })
                .collect();
            reviews.complete(
                &self.review_id,
                ReviewedPlan {
                    cluster_context: self.cluster_context.clone(),
                    kubeconfig_env_var: self.kubeconfig_env_var,
                    source_key: self.source_key,
                    connection_fingerprint: self.connection_fingerprint,
                    kind: self.kind,
                    on_failure: self.on_failure,
                    input_digest: input_digest.clone(),
                    items: reviewed,
                    guard: self.guard,
                },
            )?;
            Some(self.review_id)
        };
        Ok(PlanPreview {
            review_id,
            blocked_reason,
            kind: self.kind,
            cluster_context: self.cluster_context,
            input_digest,
            on_failure: self.on_failure,
            items,
            notices: self.notices,
        })
    }

    /// Covers the input and the exact ordered targets it led to.
    fn digest(&self, input: &[u8]) -> Result<String, AppError> {
        let targets: Vec<_> = self
            .items
            .iter()
            .map(|(item, _)| json!([item.operation, item.target, item.uid]))
            .collect();
        let bytes = serde_json::to_vec(&json!([
            self.kind,
            self.cluster_context,
            self.on_failure,
            sha256_hex(input),
            targets
        ]))
        .map_err(|error| AppError::new(error.to_string(), AppErrorKind::Serialization))?;
        Ok(sha256_hex(&bytes))
    }

    fn unconfirmable(&self) -> Option<String> {
        let has = |wanted: &[PlanItemReviewState]| {
            self.items
                .iter()
                .any(|(item, _)| wanted.contains(&item.review))
        };
        let refused = has(&[
            PlanItemReviewState::Denied,
            PlanItemReviewState::Blocked,
            PlanItemReviewState::Unavailable,
        ]);
        if self.items.is_empty() {
            Some("This Plan has no objects.".into())
        } else if refused && self.kind != PlanKind::BulkAction {
            Some("Every item has to pass its review before this Plan can start.".into())
        } else if has(&[PlanItemReviewState::Ready]) {
            None
        } else if refused {
            Some("No item passed its review.".into())
        } else {
            Some("This Plan changes nothing.".into())
        }
    }

    async fn change_live(
        &mut self,
        resource: &ApiResource,
        live: &DynamicObject,
        change: Change,
        meta: PlanItemMeta,
    ) -> Result<(), AppError> {
        let mut target = object_ref(live);
        target.api_version.clone_from(&resource.api_version);
        target.kind.clone_from(&resource.kind);
        let mut item = self.item(target, meta);
        name_managers(&mut item, live);
        item.uid.clone_from(&live.metadata.uid);
        let write = Write {
            resource: resource.clone(),
            namespace: live.metadata.namespace.clone(),
            name: item.target.name.clone(),
            change,
        };
        item.resource_version = write
            .identity()
            .map(|identity| identity.resource_version.clone());
        self.dry_run(item, write, Some(live)).await?;
        Ok(())
    }

    /// Whether the item became ready.
    async fn dry_run(
        &mut self,
        item: PlanItem,
        write: Write,
        live: Option<&DynamicObject>,
    ) -> Result<bool, AppError> {
        let Some((mut item, mut write)) = self.check(item, write).await? else {
            return Ok(false);
        };
        let hidden = write.change.may_reach_secret();
        // Nothing of a Secret is shown, and its values cannot be compared here.
        let live = live.filter(|_| !hidden);
        let before = live.map(clean_value).transpose()?;
        if let Some(before) = &before {
            item.before_yaml = Some(self.document(&item.target, before, None)?);
        }
        let mut answer = write.send(&self.client, true).await;
        if let Err(error) = &answer
            && kube_error_kind(error) == AppErrorKind::FieldManagerConflict
            && let Some(forced) = self.take_own_fields(&mut write, live).await
        {
            answer = forced;
        }
        let admitted = match answer {
            Ok(admitted) => admitted,
            Err(error)
                if matches!(write.change, Change::Evict { .. })
                    && status_code(&error) == Some(429) =>
            {
                item.notices.push(
                    "Kubernetes refuses this eviction now, most likely because of a PodDisruptionBudget. KubeCove tries again until the Pod timeout.".into(),
                );
                None
            }
            Err(error) => {
                let (state, reason) = dry_run_refusal(error, &write.change)?;
                self.refuse(item, state, reason)?;
                return Ok(false);
            }
        };
        if item.operation == PlanOperation::Cordon && !super::cordoned(admitted.as_ref()) {
            self.refuse(
                item,
                PlanItemReviewState::Blocked,
                "The server dry run did not cordon the Node. No Pods can be evicted.".into(),
            )?;
            return Ok(false);
        }
        if let Some(admitted) = admitted {
            let reviewed = write.after_value(&admitted)?;
            let kept = matches!(write.change, Change::Apply { .. })
                .then(|| kept_by_create(&admitted.metadata, &write.resource.kind))
                .flatten();
            if let Some(kept) = &kept {
                item.notices.push(format!(
                    "Not in the file, but it stays on the object: {kept}. An apply cannot remove what was set when the object was created."
                ));
            }
            if !hidden {
                item.after_yaml = Some(self.document(&item.target, &reviewed, before.as_ref())?);
            }
            if before.as_ref() == Some(&reviewed) {
                self.refuse(
                    item,
                    PlanItemReviewState::Unchanged,
                    if kept.is_some() {
                        "Nothing would change. The object still has fields that are not in the file."
                    } else {
                        "The object already matches."
                    }
                    .into(),
                )?;
                return Ok(false);
            }
            match &mut write.change {
                Change::Create { after, .. } => *after = Some(reviewed),
                Change::Patch { after, .. } | Change::Apply { after, .. } => *after = reviewed,
                Change::Sealed(sealed) => sealed.after = reviewed,
                Change::Delete { .. } | Change::Evict { .. } => {}
            }
        }
        self.push(item, Some(write))?;
        Ok(true)
    }

    /// Repeats the dry run of a conflicting apply with force. `None` when that would take a field
    /// from another manager than `KubeCove`. The first answer, which names that manager, then counts.
    async fn take_own_fields(
        &self,
        write: &mut Write,
        live: Option<&DynamicObject>,
    ) -> Option<Result<Option<DynamicObject>, kube::Error>> {
        let Change::Apply { forced, .. } = &mut write.change else {
            return None;
        };
        *forced = Some(OtherOwners::beside_kubecove(&live?.metadata)?);
        let answer = write.send(&self.client, true).await;
        match &answer {
            Ok(after) if !write.spares_other_managers(after.as_ref()) => None,
            _ => Some(answer),
        }
    }

    /// The checks that come before a dry run. `None` means that the item was refused and added.
    async fn check(
        &mut self,
        item: PlanItem,
        write: Write,
    ) -> Result<Option<(PlanItem, Write)>, AppError> {
        if self.items.len() >= MAX_PLAN_ITEMS {
            return Err(too_many_items());
        }
        if is_secret(&write.resource) && !write.change.may_reach_secret() {
            self.refuse(
                item,
                PlanItemReviewState::Blocked,
                "This Plan cannot change this Secret.".into(),
            )?;
            return Ok(None);
        }
        if self.kind == PlanKind::Manifests {
            let (group, kind) = (&write.resource.group, &write.resource.kind);
            let allowed = if write.change.creates() {
                manifest_can_create(group, kind)
            } else {
                manifest_can_apply(group, kind)
            };
            if !allowed {
                let reason = format!("A manifest Plan does not make this change to a {kind}.");
                self.refuse(item, PlanItemReviewState::Blocked, reason)?;
                return Ok(None);
            }
        }
        if let Err(error) = validate_write(&write) {
            self.refuse(item, PlanItemReviewState::Blocked, error.message)?;
            return Ok(None);
        }
        let key = (
            write.resource.group.clone(),
            write.resource.plural.clone(),
            write.namespace.clone(),
            write.name.clone(),
        );
        if let Some(first) = self.reviewed.get(&key) {
            let reason = format!("Item {} of this Plan already names this object.", first + 1);
            self.refuse(item, PlanItemReviewState::Blocked, reason)?;
            return Ok(None);
        }
        self.reviewed.insert(key, self.items.len());
        let (state, reason) = match write.permission(&self.client).await {
            Permission::Allowed => return Ok(Some((item, write))),
            Permission::Denied(reason) => (PlanItemReviewState::Denied, reason),
            Permission::Unknown(reason) => (PlanItemReviewState::Unavailable, reason),
        };
        self.refuse(item, state, reason)?;
        Ok(None)
    }

    fn item(&mut self, target: PlanObjectRef, meta: PlanItemMeta) -> PlanItem {
        if meta.required {
            self.required.insert(self.items.len());
        }
        PlanItem {
            id: format!("item-{}", self.items.len() + 1),
            operation: meta.operation,
            target,
            review: PlanItemReviewState::Ready,
            reason: None,
            effect: meta.effect,
            uid: None,
            resource_version: None,
            before_yaml: None,
            after_yaml: None,
            partial_reason: meta.partial_reason,
            managed_by: meta.managed_by,
            origin: meta.origin,
            notices: meta.notices,
        }
    }

    fn refuse(
        &mut self,
        mut item: PlanItem,
        state: PlanItemReviewState,
        reason: String,
    ) -> Result<(), AppError> {
        item.review = state;
        item.reason = Some(address_secrets::hide_in_error(
            &item.target.api_version,
            &item.target.kind,
            reason,
        ));
        self.push(item, None)
    }

    fn push(&mut self, item: PlanItem, write: Option<Write>) -> Result<(), AppError> {
        if self.items.len() >= MAX_PLAN_ITEMS {
            return Err(too_many_items());
        }
        self.items.push((item, write));
        Ok(())
    }

    /// Only for display. The compared values keep every address.
    fn document(
        &self,
        target: &PlanObjectRef,
        value: &Value,
        before: Option<&Value>,
    ) -> Result<String, AppError> {
        if !address_secrets::applies(&target.api_version) {
            return serialize_json_value_document(value, self.encoding);
        }
        let mut shown = value.clone();
        address_secrets::hide_addresses(&target.kind, &mut shown, before);
        serialize_json_value_document(&shown, self.encoding)
    }
}
