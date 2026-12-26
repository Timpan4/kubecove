//! What an operation starts from: the new release record and the objects before and after. Nothing is
//! rendered or decoded after this, so the run sends exactly what the review shows.
use super::{
    digest,
    objects::{flatten, parse_yaml, sort_for_uninstall, text},
    record::{
        RecordEnd, StoredRecord, chart, config, now, record_name, set_status,
        uses_server_side_apply,
    },
    renderer::Renderer,
    state::{pending_notice, target_blocks},
    write::Identity,
};
use crate::commands::helm::{
    engine::{ManifestObject, Refusal, ReleaseOptions, RenderFailure, RenderRequest},
    sensitive::Sensitive,
};
use crate::commands::helpers::{YamlBudget, YamlReadError, check_yaml};
use crate::models::{
    AppError, AppErrorKind, HelmOperationIntent, HelmOperationPreview, HelmOperationRequest,
    HelmReleaseCondition as Status, HelmSchemaState, HelmValuesMode,
};
use kube::Client;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub(super) struct HookSource {
    /// Its place in `hooks` of the release record.
    pub(super) index: usize,
    pub(super) record: Value,
    pub(super) object: Value,
    /// Set for an uninstall, which sends the stored text as it is.
    pub(super) yaml: Option<String>,
}

pub(super) struct Material {
    /// The record as it is while the run goes on.
    pub(super) release: Value,
    pub(super) record_name: String,
    pub(super) revision: i32,
    pub(super) labels: BTreeMap<String, String>,
    /// The record that an uninstall changes.
    pub(super) identity: Option<Identity>,
    pub(super) end: RecordEnd,
    pub(super) server_side: bool,
    /// The objects of the manifest that the change starts from.
    pub(super) base: Vec<Value>,
    /// The objects that the release has afterwards, in install order.
    pub(super) desired: Vec<Value>,
    pub(super) hooks: Vec<HookSource>,
    pub(super) crds: Vec<Value>,
    pub(super) before: Map<String, Value>,
    pub(super) after: Map<String, Value>,
    /// Objects that a template read. They can be Secrets.
    pub(super) looked_up: Vec<Value>,
    /// They can quote values.
    pub(super) warnings: Vec<String>,
}

/// Fills in what the preview says about the release and the chart. `None` when `blocked_reason` says
/// why there is nothing to review.
pub(super) async fn gather(
    client: &Client,
    request: &HelmOperationRequest,
    records: &[StoredRecord],
    renderer: &dyn Renderer,
    preview: &mut HelmOperationPreview,
) -> Result<Option<Material>, AppError> {
    let latest = records.last();
    if let Some(latest) = latest {
        preview.from_revision = Some(latest.revision);
        preview.chart_before = latest.release.as_ref().ok().and_then(chart);
    }
    match (&request.intent, latest) {
        (
            HelmOperationIntent::Install {
                chart_digest,
                values_yaml,
                ..
            },
            _,
        ) => {
            let source = Rendering {
                chart_digest,
                values_yaml,
                base: None,
                merge: false,
                latest: None,
            };
            render(client, request, &source, renderer, preview).await
        }
        (
            HelmOperationIntent::Upgrade {
                chart_digest,
                values_yaml,
                values_mode,
                ..
            },
            Some(latest),
        ) => {
            let Some(base) = upgrade_base(records) else {
                return Ok(block(
                    preview,
                    "No revision of this release was ever deployed, so there is nothing to upgrade. Uninstall it first.",
                ));
            };
            if base.revision != latest.revision {
                preview.notices.push(format!(
                    "Revision {} was never deployed, so the changes and values start from revision {}.",
                    latest.revision, base.revision
                ));
            }
            let source = Rendering {
                chart_digest,
                values_yaml,
                base: Some(readable(base)?),
                merge: *values_mode == HelmValuesMode::Merge,
                latest: Some(latest),
            };
            render(client, request, &source, renderer, preview).await
        }
        (HelmOperationIntent::Rollback { to_revision, .. }, Some(latest)) => {
            let Some(target) = records
                .iter()
                .find(|record| record.revision == *to_revision)
            else {
                return Err(AppError::new(
                    format!("This release has no revision {to_revision}."),
                    AppErrorKind::Validation,
                ));
            };
            if let Some(reason) = target_blocks(target, latest.revision) {
                return Err(AppError::new(
                    format!("Revision {to_revision} is no rollback target. {reason}"),
                    AppErrorKind::Validation,
                ));
            }
            roll_back(request, latest, target, renderer, preview)
                .await
                .map(Some)
        }
        (HelmOperationIntent::Uninstall { keep_history, .. }, Some(latest)) => {
            uninstall(request, latest, *keep_history, preview)
        }
        (_, None) => Err(AppError::new(
            "This release does not exist.",
            AppErrorKind::NotFound,
        )),
    }
}

fn block(preview: &mut HelmOperationPreview, reason: impl Into<String>) -> Option<Material> {
    preview.blocked_reason = Some(reason.into());
    None
}

fn readable(record: &StoredRecord) -> Result<&Value, AppError> {
    record.release.as_ref().map_err(|reason| {
        AppError::new(
            format!(
                "The record of revision {} cannot be read. {reason}",
                record.revision
            ),
            AppErrorKind::InvalidResource,
        )
    })
}

/// Helm's choice: the last deployed revision, or a failed one when none is deployed.
fn upgrade_base(records: &[StoredRecord]) -> Option<&StoredRecord> {
    records
        .iter()
        .rev()
        .find(|record| record.status == Status::Deployed)
        .or_else(|| {
            records
                .last()
                .filter(|record| matches!(record.status, Status::Failed | Status::Superseded))
        })
}

struct Rendering<'a> {
    chart_digest: &'a str,
    values_yaml: &'a str,
    base: Option<&'a Value>,
    merge: bool,
    latest: Option<&'a StoredRecord>,
}

async fn render(
    client: &Client,
    request: &HelmOperationRequest,
    source: &Rendering<'_>,
    renderer: &dyn Renderer,
    preview: &mut HelmOperationPreview,
) -> Result<Option<Material>, AppError> {
    let target = &request.target;
    let held = renderer.held(source.chart_digest).ok_or_else(|| {
        AppError::new(
            "This session no longer holds the chart. Fetch it again.",
            AppErrorKind::Validation,
        )
    })?;
    let details = &held.details;
    preview.chart_after = Some(details.chart.clone());
    preview.chart_digest = Some(details.digest.clone());
    preview.schema = HelmSchemaState::Absent;
    let user_values = check_values(source.values_yaml)?;
    let before = source.base.map_or_default(config);

    preview.missing_dependencies = details
        .dependencies
        .iter()
        .filter(|dependency| dependency.missing)
        .cloned()
        .collect();
    if !preview.missing_dependencies.is_empty() {
        let missing = preview
            .missing_dependencies
            .iter()
            .map(|missing| match &missing.version {
                Some(version) => format!("{} {version}", missing.name),
                None => missing.name.clone(),
            })
            .collect::<Vec<_>>()
            .join(", ");
        let reason = format!(
            "The chart does not contain its dependency {missing}. Package the chart with its dependencies."
        );
        return Ok(block(preview, reason));
    }

    let revision = source.latest.map_or(1, |latest| latest.revision + 1);
    let output = renderer
        .render(
            client,
            RenderRequest {
                archive: &held.archive,
                values_yaml: source.values_yaml,
                base_config: source.base.filter(|_| source.merge).map(|_| &before),
                release: ReleaseOptions {
                    name: &target.name,
                    namespace: &target.namespace,
                    revision,
                    is_upgrade: source.latest.is_some(),
                },
            },
        )
        .await;
    let output = match output {
        Ok(output) => output,
        Err(RenderFailure::Failed { error, looked_up }) => {
            let message = redacted(&error.message, &[&user_values, &before], &looked_up);
            // The source of the error can quote what the message hides.
            return Err(AppError::new(message, error.kind));
        }
        Err(RenderFailure::Refused {
            reason,
            message,
            looked_up,
        }) => {
            let message = redacted(&message, &[&user_values, &before], &looked_up);
            return Ok(block_refused(preview, reason, message));
        }
    };
    if details.has_schema {
        preview.schema = HelmSchemaState::Passed;
    }
    preview.lookups = output.lookups;
    if !output.unavailable_apis.is_empty() {
        preview.notices.push(format!(
            "These APIs did not answer, so the chart was rendered as if the cluster did not have them: {}.",
            output.unavailable_apis.join(", ")
        ));
    }

    let started = now();
    let is_install = source.latest.is_none();
    let (status, description) = if is_install {
        (Status::PendingInstall, "Initial install underway")
    } else {
        (Status::PendingUpgrade, "Preparing upgrade")
    };
    // A create-only POST gives Helm Update ownership. Even with the same manager
    // name, a later Apply can conflict with it. Start new releases on Helm's
    // three-way patch path and inherit SSA only from an existing SSA release.
    let server_side = source.latest.is_some_and(|latest| {
        latest.release.as_ref().is_ok_and(uses_server_side_apply)
            && source.base.is_some_and(uses_server_side_apply)
    });
    let mut release = json!({
        "name": target.name,
        "namespace": target.namespace,
        "version": revision,
        "info": {
            "first_deployed": first_deployed(source.latest, &started),
            "last_deployed": started,
            "notes": output.notes,
        },
        "chart": output.chart,
        "config": output.config,
        "manifest": output.manifest,
        "hooks": output.hooks,
        "apply_method": if server_side { "ssa" } else { "csa" },
    });
    set_status(&mut release, status, description);
    let base = match source.base {
        Some(base) => decode(renderer, &[text(base, "/manifest")])
            .await?
            .into_iter()
            .flatten()
            .collect(),
        None => Vec::new(),
    };
    Ok(Some(Material {
        hooks: hook_sources(&release, objects(output.hook_objects))?,
        record_name: record_name(&target.name, revision),
        release,
        revision,
        labels: source.latest.map_or_default(|latest| latest.labels.clone()),
        identity: None,
        end: RecordEnd::Deployed,
        server_side,
        base,
        desired: flatten(objects(output.objects)),
        crds: flatten(objects(output.crds)),
        before,
        after: output.config,
        looked_up: output.lookup_objects,
        warnings: output.warnings,
    }))
}

fn block_refused(
    preview: &mut HelmOperationPreview,
    reason: Refusal,
    message: String,
) -> Option<Material> {
    let blocked = match reason {
        Refusal::Schema => {
            preview.schema = HelmSchemaState::Failed;
            preview.schema_message = Some(message);
            "The values do not match the chart's schema.".into()
        }
        Refusal::Dependencies => {
            format!("The chart does not contain all of its dependencies. {message}")
        }
        Refusal::KubeVersion => {
            format!("The chart does not support the Kubernetes version of this cluster. {message}")
        }
        Refusal::Other => format!("The chart cannot be rendered. {message}"),
    };
    block(preview, blocked)
}

/// Says where the YAML is wrong and never quotes it.
fn check_values(values_yaml: &str) -> Result<Map<String, Value>, AppError> {
    let invalid = |message: String| Err(AppError::new(message, AppErrorKind::Validation));
    if serde_yaml::Deserializer::from_str(values_yaml).count() > 1 {
        return invalid("The values must be one YAML document.".into());
    }
    if let Err(YamlReadError::TooLarge) = check_yaml(values_yaml, &mut YamlBudget::default()) {
        return invalid("The values expand to more data than KubeCove reads.".into());
    }
    match serde_yaml::from_str::<serde_yaml::Value>(values_yaml) {
        Ok(serde_yaml::Value::Null) => Ok(Map::new()),
        Ok(value @ serde_yaml::Value::Mapping(_)) => match super::objects::json_value(value) {
            Value::Object(values) => Ok(values),
            _ => Ok(Map::new()),
        },
        Ok(_) => invalid("The values must be a YAML mapping.".into()),
        Err(error) => invalid(match error.location() {
            Some(location) => format!(
                "The values are not valid YAML at line {}, column {}.",
                location.line(),
                location.column()
            ),
            None => "The values are not valid YAML.".into(),
        }),
    }
}

/// The reason why a chart did not render, without a value of the user or of an object it read.
fn redacted(message: &str, configs: &[&Map<String, Value>], looked_up: &[Value]) -> String {
    [
        every_value(configs),
        Sensitive::collect([], looked_up),
        // A credential under its own name in another kind, such as a ConfigMap.
        Sensitive::collect(looked_up.iter().filter_map(Value::as_object), []),
    ]
    .iter()
    .fold(message.to_owned(), |message, hidden| hidden.text(&message))
}

/// Without a render nothing says which values end up in a Secret, so all of them count as secret.
fn every_value(configs: &[&Map<String, Value>]) -> Sensitive {
    fn collect(value: &Value, found: &mut Map<String, Value>) {
        match value {
            Value::Object(fields) => fields.values().for_each(|field| collect(field, found)),
            Value::Array(items) => items.iter().for_each(|item| collect(item, found)),
            Value::String(text) => {
                found.insert(found.len().to_string(), json!(text));
                // The parser's message can quote one line of a longer text.
                for line in text.lines().map(str::trim).filter(|line| *line != text) {
                    found.insert(found.len().to_string(), json!(line));
                }
            }
            Value::Number(number) => {
                found.insert(found.len().to_string(), json!(number.to_string()));
            }
            Value::Bool(_) | Value::Null => {}
        }
    }
    let mut found = Map::new();
    for config in configs {
        config.values().for_each(|value| collect(value, &mut found));
    }
    let secret = json!({ "kind": "Secret", "stringData": found });
    Sensitive::collect(configs.iter().copied(), [&secret])
}

fn first_deployed(latest: Option<&StoredRecord>, started: &str) -> String {
    latest
        .and_then(|latest| latest.release.as_ref().ok())
        .map(|release| text(release, "/info/first_deployed"))
        .filter(|first| !first.is_empty())
        .unwrap_or(started)
        .to_owned()
}

fn objects(decoded: Vec<ManifestObject>) -> Vec<Value> {
    decoded.into_iter().map(|decoded| decoded.object).collect()
}

async fn decode(renderer: &dyn Renderer, manifests: &[&str]) -> Result<Vec<Vec<Value>>, AppError> {
    let decoded = renderer.decode(manifests).await?;
    Ok(decoded
        .into_iter()
        .map(|decoded| flatten(objects(decoded)))
        .collect())
}

fn stored_hooks(release: &Value) -> Vec<Value> {
    release
        .get("hooks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn hook_sources(release: &Value, objects: Vec<Value>) -> Result<Vec<HookSource>, AppError> {
    let hooks = stored_hooks(release);
    if hooks.len() != objects.len() {
        return Err(one_object_each());
    }
    Ok(hooks
        .into_iter()
        .zip(objects)
        .enumerate()
        .map(|(index, (record, object))| HookSource {
            index,
            record,
            object,
            yaml: None,
        })
        .collect())
}

fn one_object_each() -> AppError {
    AppError::new(
        "A hook of this release does not hold exactly one object.",
        AppErrorKind::InvalidResource,
    )
}

async fn roll_back(
    request: &HelmOperationRequest,
    latest: &StoredRecord,
    target: &StoredRecord,
    renderer: &dyn Renderer,
    preview: &mut HelmOperationPreview,
) -> Result<Material, AppError> {
    let current = readable(latest)?;
    let wanted = readable(target)?;
    let revision = latest.revision + 1;
    let started = now();
    let mut release = wanted.clone();
    release["version"] = json!(revision);
    release["info"] = json!({
        "first_deployed": first_deployed(Some(latest), &started),
        "last_deployed": started,
        "notes": text(wanted, "/info/notes"),
        "rollback_revision": target.revision,
    });
    let server_side = uses_server_side_apply(current) && uses_server_side_apply(wanted);
    release["apply_method"] = json!(if server_side { "ssa" } else { "csa" });
    set_status(
        &mut release,
        Status::PendingRollback,
        &format!("Rollback to {}", target.revision),
    );
    if let Some(hooks) = release.get_mut("hooks").and_then(Value::as_array_mut) {
        for hook in hooks {
            hook["last_run"] = json!({ "phase": "" });
        }
    }

    let hooks = stored_hooks(&release);
    let mut manifests = vec![text(current, "/manifest"), text(wanted, "/manifest")];
    manifests.extend(hooks.iter().map(|hook| text(hook, "/manifest")));
    let mut decoded = decode(renderer, &manifests).await?.into_iter();
    let base = decoded.next().unwrap_or_default();
    let desired = decoded.next().unwrap_or_default();
    let hook_objects = decoded
        .map(|objects| <[Value; 1]>::try_from(objects).map(|[object]| object))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| one_object_each())?;

    preview.chart_after = chart(wanted);
    preview.notices.extend(pending_notice(latest));
    preview
        .notices
        .push("A rollback does not restore data that a hook or a workload changed.".into());
    preview
        .notices
        .push("It leaves the CRDs as they are and does not undo what earlier hooks did.".into());
    Ok(Material {
        hooks: hook_sources(&release, hook_objects)?,
        record_name: record_name(&request.target.name, revision),
        revision,
        labels: target.labels.clone(),
        identity: None,
        end: RecordEnd::Deployed,
        server_side,
        base,
        desired,
        crds: stored_crds(wanted),
        before: config(current),
        after: config(wanted),
        looked_up: Vec::new(),
        warnings: Vec::new(),
        release,
    })
}

/// Works without the engine.
fn uninstall(
    request: &HelmOperationRequest,
    latest: &StoredRecord,
    keep_history: bool,
    preview: &mut HelmOperationPreview,
) -> Result<Option<Material>, AppError> {
    let current = readable(latest)?;
    let place = format!("{}/{}", request.target.namespace, request.target.name);
    let already = latest.status == Status::Uninstalled;
    if already && keep_history {
        return Ok(block(
            preview,
            "This release is already uninstalled and its history is kept.",
        ));
    }
    preview.effect = match (already, keep_history) {
        (true, _) => {
            format!("Delete the history of release {place}. Its objects are already uninstalled.")
        }
        (false, true) => format!("Delete the objects of release {place} and keep its history."),
        (false, false) => format!("Delete the objects of release {place} and its history."),
    };
    if !already {
        preview.notices.push(
            "CRDs from the chart's crds directory, objects with the keep policy and PersistentVolumeClaims that a StatefulSet made stay in the cluster.".into(),
        );
    }
    let mut release = current.clone();
    if release["info"].is_object() {
        release["info"]["deleted"] = json!(now());
    }
    set_status(
        &mut release,
        Status::Uninstalling,
        "Deletion in progress (or silently failed)",
    );
    let mut base = Vec::new();
    let mut hooks = Vec::new();
    if !already {
        base = parse_yaml(text(current, "/manifest"))?;
        sort_for_uninstall(&mut base);
        for (index, record) in stored_hooks(current).into_iter().enumerate() {
            let yaml = text(&record, "/manifest").to_owned();
            let [object] =
                <[Value; 1]>::try_from(parse_yaml(&yaml)?).map_err(|_| one_object_each())?;
            hooks.push(HookSource {
                index,
                record,
                object,
                yaml: Some(yaml),
            });
        }
    }
    Ok(Some(Material {
        record_name: latest.name.clone(),
        revision: latest.revision,
        labels: latest.labels.clone(),
        identity: Some(latest.identity.clone()),
        end: if keep_history {
            RecordEnd::Uninstalled
        } else {
            RecordEnd::Removed
        },
        server_side: false,
        base,
        desired: Vec::new(),
        hooks,
        crds: if already {
            Vec::new()
        } else {
            stored_crds(current)
        },
        before: config(current),
        after: config(current),
        looked_up: Vec::new(),
        warnings: Vec::new(),
        release,
    }))
}

/// The CRD files in the stored chart. A record does not hold those of a subchart.
fn stored_crds(release: &Value) -> Vec<Value> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    release
        .pointer("/chart/files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|file| text(file, "/name").starts_with("crds/"))
        .filter_map(|file| STANDARD.decode(text(file, "/data")).ok())
        .filter_map(|data| String::from_utf8(data).ok())
        .filter_map(|yaml| parse_yaml(&yaml).ok())
        .flatten()
        .filter(|object| super::objects::kind_of(object) == super::objects::CRD)
        .collect()
}

/// Shown for every operation that sets values.
pub(super) fn values_digest(
    request: &HelmOperationRequest,
    material: &Material,
) -> Result<Option<String>, AppError> {
    if material.end != RecordEnd::Deployed {
        return Ok(None);
    }
    digest::of_values(&request.target, &material.after).map(Some)
}
