//! Builds the review. It writes nothing, and only dry runs leave it.
use super::{
    ReviewedHelmOperation,
    access::check_records,
    crds, hooks,
    items::{self, Items},
    live::{self, Cluster},
    material::{self, Material},
    objects::{CRD, Release, kind_of, title},
    owners,
    record::{RecordEnd, RecordPlan, RecordStore, StoredRecord, set_status},
    renderer::Renderer,
    state,
    store::HelmRunRegistry,
    write::Expected,
};
use crate::commands::{ClusterAccess, helm::sensitive::Sensitive};
use crate::models::{
    AppError, AppErrorKind, HelmOperationIntent, HelmOperationKind, HelmOperationPreview,
    HelmOperationRequest, HelmReleaseCondition, HelmSchemaState, HelmStorageKind,
    PlanItemReviewState, PlanOperation,
};
use kube::Client;
use serde_json::Value;
use std::{collections::BTreeSet, fmt::Write as _};

/// Without a reviewed operation when `blocked_reason` says why it cannot be confirmed.
pub(super) async fn prepare(
    request: HelmOperationRequest,
    renderer: &dyn Renderer,
    runs: &HelmRunRegistry,
) -> Result<(HelmOperationPreview, Option<ReviewedHelmOperation>), AppError> {
    let target = &request.target;
    let operation = request.intent.kind();
    let access = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?;
    let (client, connection_fingerprint) =
        access.preview_client_bound(&target.cluster_context).await?;
    let storage = if operation == HelmOperationKind::Install {
        HelmStorageKind::Secret
    } else {
        request.storage_kind
    };
    let records = RecordStore::new(&client, storage, target).list().await?;
    let active = runs.works_on(target);
    refuse(&client, &request, &records, renderer, active).await?;

    let mut preview = outline(&request, records.last().map(|latest| latest.revision));
    let gathered = Box::pin(material::gather(
        &client,
        &request,
        &records,
        renderer,
        &mut preview,
    ))
    .await?;
    let Some(mut material) = gathered else {
        return Ok((preview, None));
    };
    preview.values_digest = material::values_digest(&request, &material)?;
    let renders = matches!(
        operation,
        HelmOperationKind::Install | HelmOperationKind::Upgrade
    );
    if renders && let Some(reason) = crds::foreign(&material.crds) {
        preview.blocked_reason = Some(reason);
        return Ok((preview, None));
    }
    if request.skip_hooks {
        preview
            .notices
            .push("The hooks of the chart are skipped.".into());
    }
    if let Err(refusal) = check_records(
        &client,
        state::record_verbs(operation),
        storage,
        &target.namespace,
    )
    .await
    {
        preview.blocked_reason = Some(refusal.reason);
        return Ok((preview, None));
    }
    let Some(new_namespace) = new_namespace(&client, &request, &mut preview).await? else {
        return Ok((preview, None));
    };

    let changes = Box::pin(changes(
        &client,
        &request,
        &material,
        &records,
        new_namespace,
        renderer,
        &mut preview,
    ))
    .await?;
    // Existing objects still undergo SSA conflict checks in this review. Helm
    // stores one method per revision, so a POST during upgrade or rollback
    // requires three-way patches on the next revision, including from the CLI.
    if material.server_side
        && preview
            .items
            .iter()
            .any(|item| item.operation == PlanOperation::Create)
    {
        material.release["apply_method"] = Value::from("csa");
        preview.notices.push(
            "This revision creates objects, so future upgrades will use Helm's three-way patches for the whole release.".into(),
        );
    }
    let record = plan_record(&client, &request, storage, material, records, &mut preview);
    let Some(record) = record.filter(|_| preview.blocked_reason.is_none()) else {
        return Ok((preview, None));
    };
    let reviewed = ReviewedHelmOperation {
        operation,
        source_key: access.source_key().to_owned(),
        connection_fingerprint,
        storage,
        record,
        expected: changes.expected,
        items: changes.items.reviewed,
        hooks: changes.hooks,
        crds: changes.crds,
        sensitive: changes.sensitive,
        kubeconfig_env_var: request.kubeconfig_env_var,
        target: request.target,
    };
    Ok((preview, Some(reviewed)))
}

/// What rules the operation out before anything is rendered.
async fn refuse(
    client: &Client,
    request: &HelmOperationRequest,
    records: &[StoredRecord],
    renderer: &dyn Renderer,
    active: bool,
) -> Result<(), AppError> {
    let target = &request.target;
    let operation = request.intent.kind();
    let invalid = |message: String| Err(AppError::new(message, AppErrorKind::Validation));
    let expected = match request.intent {
        HelmOperationIntent::Install { .. } => None,
        HelmOperationIntent::Upgrade {
            expected_revision, ..
        }
        | HelmOperationIntent::Rollback {
            expected_revision, ..
        }
        | HelmOperationIntent::Uninstall {
            expected_revision, ..
        } => Some(expected_revision),
    };
    if let (Some(expected), Some(latest)) = (expected, records.last())
        && expected != latest.revision
    {
        return invalid(format!(
            "Release {}/{} is at revision {} now. Review it again.",
            target.namespace, target.name, latest.revision
        ));
    }
    if let Some(reason) = state::history_blocks(operation, records, target, active) {
        return invalid(reason);
    }
    if operation == HelmOperationKind::Install {
        // Another client can keep its records in ConfigMaps.
        let other = RecordStore::new(client, HelmStorageKind::ConfigMap, target)
            .list()
            .await?;
        if let Some(reason) = state::history_blocks(operation, &other, target, active) {
            return invalid(reason);
        }
    }
    if operation != HelmOperationKind::Uninstall
        && let Some(reason) = state::engine_blocks(operation, &renderer.status().await)
    {
        return invalid(reason);
    }
    Ok(())
}

fn outline(request: &HelmOperationRequest, current: Option<i32>) -> HelmOperationPreview {
    let target = &request.target;
    let place = format!("{}/{}", target.namespace, target.name);
    let next = current.unwrap_or_default() + 1;
    let (effect, new_revision) = match &request.intent {
        HelmOperationIntent::Install { .. } => (
            format!("Install release {place} as revision {next}."),
            Some(next),
        ),
        HelmOperationIntent::Upgrade { .. } => (
            format!("Upgrade release {place} to revision {next}."),
            Some(next),
        ),
        HelmOperationIntent::Rollback { to_revision, .. } => (
            format!(
                "Apply the stored manifest of revision {to_revision} to release {place} and record it as revision {next}."
            ),
            Some(next),
        ),
        // `material` knows what is left of the release.
        HelmOperationIntent::Uninstall { .. } => (String::new(), None),
    };
    HelmOperationPreview {
        review_id: None,
        blocked_reason: None,
        target: target.clone(),
        operation: request.intent.kind(),
        effect,
        from_revision: current,
        new_revision,
        chart_before: None,
        chart_after: None,
        chart_digest: None,
        values_digest: None,
        owners: Vec::new(),
        owners_gap: None,
        values: Vec::new(),
        schema: HelmSchemaState::NotApplicable,
        schema_message: None,
        missing_dependencies: Vec::new(),
        items: Vec::new(),
        hooks: Vec::new(),
        crds: Vec::new(),
        lookups: Vec::new(),
        notices: Vec::new(),
    }
}

/// Whether an install has to create its namespace. `None` when it may not, and then nothing can go
/// ahead.
async fn new_namespace(
    client: &Client,
    request: &HelmOperationRequest,
    preview: &mut HelmOperationPreview,
) -> Result<Option<bool>, AppError> {
    let HelmOperationIntent::Install {
        create_namespace, ..
    } = &request.intent
    else {
        return Ok(Some(false));
    };
    let name = &request.target.namespace;
    match live::get(client, &items::namespace_target(name)).await {
        Ok(Some(_)) => Ok(Some(false)),
        Ok(None) if *create_namespace => Ok(Some(true)),
        Ok(None) => {
            preview.blocked_reason = Some(format!(
                "Namespace {name} does not exist. Let the install create it, or choose another one."
            ));
            Ok(None)
        }
        // Many users may only read inside their namespace. The dry runs then show if it exists.
        Err(error) if error.kind == AppErrorKind::Forbidden => Ok(Some(false)),
        Err(error) => Err(error),
    }
}

struct Changes {
    items: Items,
    hooks: Vec<hooks::ReviewedHook>,
    crds: Vec<super::ReviewedCrd>,
    expected: Vec<Expected>,
    sensitive: Sensitive,
}

async fn changes(
    client: &Client,
    request: &HelmOperationRequest,
    material: &Material,
    records: &[StoredRecord],
    new_namespace: bool,
    renderer: &dyn Renderer,
    preview: &mut HelmOperationPreview,
) -> Result<Changes, AppError> {
    let target = &request.target;
    let operation = request.intent.kind();
    let selected = if request.skip_hooks {
        Vec::new()
    } else {
        hooks::selected(&material.hooks, operation)
    };
    let created: &[Value] = if operation == HelmOperationKind::Install {
        &material.crds
    } else {
        &[]
    };
    let objects: Vec<&Value> = material
        .desired
        .iter()
        .chain(&material.base)
        .chain(selected.iter().map(|(_, hook)| &hook.object))
        .chain(&material.crds)
        .collect();
    let cluster = Cluster::read(client, &objects, created, &target.namespace).await?;
    let live = cluster.values()?;

    // Both sides of every change, and also the hooks that do not run.
    let sensitive = Sensitive::collect(
        [&material.before, &material.after],
        objects
            .iter()
            .copied()
            .chain(material.hooks.iter().map(|hook| &hook.object))
            .chain(&live)
            .chain(&material.looked_up),
    );
    let owners = owners::find(
        client,
        // Another release or tool can have brought a CRD of the crds directory.
        material
            .base
            .iter()
            .chain(live.iter().filter(|object| kind_of(object) != CRD)),
        cluster.gap().map(|gap| sensitive.text(&gap)),
    )
    .await;
    preview.owners = owners.found;
    preview.owners_gap = owners.gap;
    if material.end == RecordEnd::Deployed {
        preview.values = sensitive.changes(&material.before, &material.after);
    }
    preview
        .notices
        .extend(material.warnings.iter().map(|text| sensitive.text(text)));

    let mut new_namespaces: BTreeSet<String> = material
        .desired
        .iter()
        .filter(|object| kind_of(object) == "Namespace")
        .filter_map(|object| cluster.target(object).ok())
        .filter(|target| matches!(cluster.find(target), Ok(None)))
        .map(|target| target.name)
        .collect();
    let mut first = Items::default();
    let mut expected = Vec::new();
    if new_namespace {
        new_namespaces.insert(target.namespace.clone());
        let (shown, reviewed) = items::namespace(client, &target.namespace).await?;
        first.shown.push(shown);
        first.reviewed.push(reviewed);
        expected.push(Expected {
            target: items::namespace_target(&target.namespace),
            identity: None,
        });
    }
    let context = items::Context {
        client,
        cluster: &cluster,
        material,
        release: Release {
            name: &target.name,
            namespace: &target.namespace,
        },
        new_namespaces,
        sensitive: &sensitive,
        owner: preview.owners.first().map(|owner| owner.object.clone()),
    };
    let rest = items::review(&context, renderer).await?;
    expected.extend(items::expected(&context)?);
    first.shown.extend(rest.shown);
    first.reviewed.extend(rest.reviewed);

    let crds = crds::review(client, &cluster, &material.crds, operation, &sensitive).await?;
    expected.extend(crds.expected);
    let (shown_hooks, hooks): (Vec<_>, Vec<_>) = hooks::review(
        client,
        &cluster,
        &selected,
        context.release,
        records,
        new_namespace,
        &sensitive,
    )
    .await?
    .into_iter()
    .unzip();

    preview.items = first.shown;
    first.shown = Vec::new();
    preview.hooks = shown_hooks;
    preview.crds = crds.shown;
    preview.blocked_reason = first_refusal(preview).or(crds.blocked);
    Ok(Changes {
        items: first,
        hooks: hooks.into_iter().flatten().collect(),
        crds: crds.reviewed,
        expected,
        sensitive,
    })
}

fn first_refusal(preview: &HelmOperationPreview) -> Option<String> {
    let items = preview
        .items
        .iter()
        .filter(|item| {
            matches!(
                item.review,
                PlanItemReviewState::Denied
                    | PlanItemReviewState::Blocked
                    | PlanItemReviewState::Unavailable
            )
        })
        .map(|item| (&item.target, item.reason.as_deref()));
    let hooks = preview
        .hooks
        .iter()
        .filter(|hook| hook.blocked_reason.is_some())
        .map(|hook| (&hook.target, hook.blocked_reason.as_deref()));
    let mut refused = items.chain(hooks);
    let (target, reason) = refused.next()?;
    let more = refused.count();
    let mut message = format!(
        "{}: {}",
        title(target),
        reason.unwrap_or("It cannot be changed.")
    );
    if more > 0 {
        let _ = write!(message, " {more} more cannot be changed either.");
    }
    Some(message)
}

/// `None` when Kubernetes could not store the record.
fn plan_record(
    client: &Client,
    request: &HelmOperationRequest,
    storage: HelmStorageKind,
    material: Material,
    reviewed: Vec<StoredRecord>,
    preview: &mut HelmOperationPreview,
) -> Option<RecordPlan> {
    // The final record is the largest one, and it must fit too.
    let mut last = material.release.clone();
    set_status(
        &mut last,
        HelmReleaseCondition::Uninstalled,
        &"x".repeat(200),
    );
    let fits = RecordStore::new(client, storage, &request.target).object(
        &material.record_name,
        &material.labels,
        &last,
        None,
    );
    if let Err(error) = fits {
        preview.blocked_reason.get_or_insert(error.message);
        return None;
    }
    Some(RecordPlan {
        name: material.record_name,
        revision: material.revision,
        labels: material.labels,
        release: material.release,
        identity: material.identity,
        reviewed,
        end: material.end,
    })
}
