//! One rendered object beside the API server's dry run and the live object. A part that could not
//! be read keeps its own state, so it never looks like an equal or a missing object.
use super::cluster::served_kind;
use super::fields::leaves;
use super::objects::{has_withheld, is_secret, object_ref, redacted, same_kind_and_name};
use super::project::{RenderedObject, invalid};
use super::render::without_server_fields;
use crate::commands::ClusterAccess;
use crate::commands::helpers::{
    serialize_json_value_document, validate_namespace, validate_path_segment,
};
use crate::models::{
    AppError, AppErrorKind, ManifestLiveComparison, ManifestLiveComparisonRequest, ManifestPart,
    ManifestPartField, ManifestPartState, PlanItemOrigin, PlanObjectRef, YamlEncoding,
    kube_error_kind, redact_sensitive_detail,
};
use kube::Error as KubeError;
use kube::api::{Api, DynamicObject, ObjectMeta, Patch, PatchParams};
use kubecove_kube::commands::plan::OtherOwners;
use serde_json::Value;
use std::collections::BTreeSet;

const FIELD_MANAGER: &str = "kubecove";

/// A part as the API server answered it.
type Part = Result<Value, (ManifestPartState, String)>;

pub(super) fn find<'a>(
    objects: &'a [RenderedObject],
    wanted: &PlanObjectRef,
) -> Result<&'a RenderedObject, AppError> {
    objects
        .iter()
        .find(|object| {
            object_ref(&object.value).is_some_and(|object| {
                same_kind_and_name(&object, wanted) && object.namespace == wanted.namespace
            })
        })
        .ok_or_else(|| invalid("This entry does not render that object"))
}

pub(super) async fn compare(
    request: ManifestLiveComparisonRequest,
    rendered: RenderedObject,
) -> Result<ManifestLiveComparison, AppError> {
    let mut object = object_ref(&rendered.value)
        .ok_or_else(|| invalid("This object has no apiVersion, kind or name"))?;
    validate_path_segment(&object.name, "name")?;
    validate_namespace(object.namespace.as_deref())?;
    validate_namespace(request.default_namespace.as_deref())?;
    let mut local = without_server_fields(rendered.value);
    let encoding = request.yaml_encoding;
    let secret = is_secret(&local);
    // A dry run or a comparison would treat the marker as the value.
    if secret || has_withheld(&local) {
        let reason = if secret {
            "KubeCove does not compare Secret values."
        } else {
            "A value of this object is withheld, so KubeCove does not compare it."
        };
        let withheld = || Err((ManifestPartState::Withheld, reason.to_owned()));
        let parts = (redacted(&local), withheld(), withheld());
        return assemble(
            request.cluster_context,
            object,
            rendered.origin,
            parts,
            encoding,
        );
    }
    let (admission, live) = read(&request, &mut object, &mut local).await;
    let parts = (local, admission, live);
    assemble(
        request.cluster_context,
        object,
        rendered.origin,
        parts,
        encoding,
    )
}

/// Fills in the default namespace, then sends one dry run and one read.
async fn read(
    request: &ManifestLiveComparisonRequest,
    object: &mut PlanObjectRef,
    local: &mut Value,
) -> (Part, Part) {
    let both = |state, reason: String| (Err((state, reason.clone())), Err((state, reason)));
    let client = async {
        ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?
            .preview_client(&request.cluster_context)
            .await
    };
    let client = match client.await {
        Ok(client) => client,
        Err(error) => {
            let reason = format!("The cluster could not be reached: {}", error.message);
            return both(ManifestPartState::Unavailable, reason);
        }
    };
    let kind = match served_kind(&client, object).await {
        Ok(Some(kind)) => kind,
        Ok(None) => {
            let reason = format!(
                "This cluster does not serve {} {}.",
                object.api_version, object.kind
            );
            return both(ManifestPartState::Unavailable, reason);
        }
        Err(error) => {
            let (state, reason) = refusal(&error);
            return both(state, reason);
        }
    };
    if !kind.namespaced {
        object.namespace = None;
    } else if object.namespace.is_none() {
        object.namespace.clone_from(&request.default_namespace);
    }
    if let Some(Value::Object(metadata)) = local.get_mut("metadata") {
        match &object.namespace {
            Some(namespace) => metadata.insert("namespace".into(), namespace.clone().into()),
            None => metadata.remove("namespace"),
        };
    }
    let Some(api) = kind.api(client, object.namespace.as_deref()) else {
        let reason = "This object names no namespace. Set a default namespace.".to_owned();
        return both(ManifestPartState::Unavailable, reason);
    };
    let params = PatchParams::apply(FIELD_MANAGER).dry_run();
    let patch = Patch::Apply(&*local);
    let (mut admission, live) = tokio::join!(
        api.patch(&object.name, &params, &patch),
        api.get_opt(&object.name)
    );
    if let Err(error) = &admission
        && kube_error_kind(error) == AppErrorKind::FieldManagerConflict
        && let Ok(Some(live)) = &live
        && let Some(forced) = take_own_fields(&api, &object.name, local, &live.metadata).await
    {
        admission = forced;
    }
    let value = |object: DynamicObject| {
        serde_json::to_value(object).map_err(|_| {
            (
                ManifestPartState::Unavailable,
                "The answer of the API server could not be read.".to_owned(),
            )
        })
    };
    let admission = admission.map_err(|error| refusal(&error)).and_then(value);
    let live = match live {
        Ok(Some(object)) => value(object),
        Ok(None) => Err((
            ManifestPartState::NotFound,
            "This object does not exist in the cluster.".to_owned(),
        )),
        Err(error) => Err(refusal(&error)),
    };
    (admission, live)
}

/// Repeats a conflicting dry run with force, by the rule that a Plan follows (ADR 0045). `None`
/// when that would take a field from another manager than `KubeCove`. The first answer then counts.
async fn take_own_fields(
    api: &Api<DynamicObject>,
    name: &str,
    local: &Value,
    live: &ObjectMeta,
) -> Option<Result<DynamicObject, KubeError>> {
    let others = OtherOwners::beside_kubecove(live)?;
    // The API server refuses the request when the owners changed after they were read.
    let mut manifest = local.clone();
    let metadata = manifest.get_mut("metadata")?.as_object_mut()?;
    metadata.insert("uid".into(), live.uid.clone()?.into());
    metadata.insert(
        "resourceVersion".into(),
        live.resource_version.clone()?.into(),
    );
    let params = PatchParams::apply(FIELD_MANAGER).force().dry_run();
    let answer = api.patch(name, &params, &Patch::Apply(&manifest)).await;
    match &answer {
        Ok(after) if !others.keep_everything(&after.metadata) => None,
        _ => Some(answer),
    }
}

/// RBAC and admission both answer 403. Only RBAC names a user who cannot do something.
pub(super) fn refusal(error: &KubeError) -> (ManifestPartState, String) {
    let KubeError::Api(status) = error else {
        return (
            ManifestPartState::Unavailable,
            "The cluster did not answer this request.".to_owned(),
        );
    };
    let message = redact_sensitive_detail(&status.message);
    let lower = message.to_ascii_lowercase();
    let state = match status.code {
        _ if lower.contains("does not support dry run") => ManifestPartState::Unavailable,
        403 if lower.contains("user \"") && lower.contains(" cannot ") => ManifestPartState::Denied,
        400 | 403 | 404 | 405 | 409 | 415 | 422 => ManifestPartState::Refused,
        _ => ManifestPartState::Unavailable,
    };
    (state, message)
}

fn assemble(
    cluster_context: String,
    object: PlanObjectRef,
    origin: PlanItemOrigin,
    (local, admission, live): (Value, Part, Part),
    encoding: YamlEncoding,
) -> Result<ManifestLiveComparison, AppError> {
    let admission = admission.map(comparable);
    let live = live.map(comparable);
    Ok(ManifestLiveComparison {
        cluster_context,
        object,
        origin,
        fields: fields(&local, admission.as_ref().ok(), live.as_ref().ok()),
        local: part(Ok(local), encoding)?,
        admission: part(admission, encoding)?,
        live: part(live, encoding)?,
    })
}

fn part(part: Part, encoding: YamlEncoding) -> Result<ManifestPart, AppError> {
    Ok(match part {
        Ok(value) => ManifestPart {
            state: ManifestPartState::Available,
            yaml: Some(serialize_json_value_document(&value, encoding)?),
            reason: None,
        },
        Err((state, reason)) => ManifestPart {
            state,
            yaml: None,
            reason: Some(reason),
        },
    })
}

/// Without the server's bookkeeping, which differs in every copy.
fn comparable(value: Value) -> Value {
    let mut value = without_server_fields(value);
    if let Some(Value::Object(metadata)) = value.get_mut("metadata")
        && let Some(Value::Object(annotations)) = metadata.get_mut("annotations")
    {
        annotations.remove("kubectl.kubernetes.io/last-applied-configuration");
        if annotations.is_empty() {
            metadata.remove("annotations");
        }
    }
    value
}

fn fields(
    local: &Value,
    admission: Option<&Value>,
    live: Option<&Value>,
) -> Vec<ManifestPartField> {
    if admission.is_none() && live.is_none() {
        return Vec::new();
    }
    let local = leaves(local);
    let admission = admission.map(leaves);
    let live = live.map(leaves);
    let paths: BTreeSet<&String> = local
        .keys()
        .chain(admission.iter().flat_map(|part| part.keys()))
        .chain(live.iter().flat_map(|part| part.keys()))
        .collect();
    paths
        .into_iter()
        .filter_map(|path| {
            let own = local.get(path);
            let admitted = admission.as_ref().map(|part| part.get(path));
            let current = live.as_ref().map(|part| part.get(path));
            let same = [admitted, current]
                .into_iter()
                .flatten()
                .all(|value| value == own);
            (!same).then(|| ManifestPartField {
                path: path.clone(),
                local: own.cloned(),
                admission: admitted.flatten().cloned(),
                live: current.flatten().cloned(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::yaml::origin;
    use super::*;
    use crate::commands::ClientIntent;
    use crate::commands::operations::tests::{json_response, mock_cluster};
    use http::Method;
    use serde_json::json;

    fn service(port: u32) -> Value {
        json!({
            "apiVersion": "v1", "kind": "Service",
            "metadata": {"name": "api"},
            "spec": {"ports": [{"port": port}]}
        })
    }

    fn compare_service(
        value: Value,
    ) -> impl Future<Output = Result<ManifestLiveComparison, AppError>> {
        let request = ManifestLiveComparisonRequest {
            cluster_context: "kind-kind".into(),
            files: Vec::new(),
            entry: crate::models::ManifestEntryRef {
                kind: crate::models::ManifestEntryKind::Manifests,
                path: String::new(),
            },
            object: object_ref(&value).unwrap(),
            default_namespace: Some("shop".into()),
            yaml_encoding: YamlEncoding::Yaml,
            kubeconfig_env_var: None,
        };
        let rendered = RenderedObject {
            value,
            origin: origin("a.yaml", 1),
        };
        compare(request, rendered)
    }

    fn denied(message: &str) -> Value {
        json!({
            "apiVersion": "v1", "kind": "Status", "status": "Failure",
            "code": 403, "reason": "Forbidden", "message": message
        })
    }

    // Failure mode: a denied dry run hides the live object, or reads as an equal object.
    #[tokio::test]
    async fn each_part_keeps_its_own_answer_and_only_a_dry_run_is_sent() {
        for (message, state) in [
            (
                "services \"api\" is forbidden: User \"me\" cannot patch resource",
                ManifestPartState::Denied,
            ),
            (
                "admission webhook \"policy\" denied the request: no owner",
                ManifestPartState::Refused,
            ),
        ] {
            let (cluster, mut handle) = mock_cluster();
            let answers = async {
                for _ in 0..2 {
                    let (request, send) = handle.next_request().await.expect("request");
                    assert!(
                        request
                            .uri()
                            .path()
                            .ends_with("/namespaces/shop/services/api")
                    );
                    if request.method() == Method::PATCH {
                        let query = request.uri().query().unwrap_or_default();
                        assert!(query.contains("dryRun=All"), "{query}");
                        assert!(!query.contains("force=true"), "{query}");
                        send.send_response(json_response(403, denied(message)));
                    } else {
                        assert_eq!(request.method(), Method::GET);
                        send.send_response(json_response(200, service(81)));
                    }
                }
            };
            let (result, ()) = tokio::join!(
                cluster.scope().run(Box::pin(compare_service(service(80)))),
                answers
            );
            let result = result.unwrap();
            assert_eq!(cluster.intents(), [ClientIntent::Preview]);
            assert_eq!(result.admission.state, state);
            assert!(result.admission.yaml.is_none() && result.admission.reason.is_some());
            assert_eq!(result.live.state, ManifestPartState::Available);
            let port = result
                .fields
                .iter()
                .find(|field| field.path == "spec.ports[0].port")
                .unwrap();
            assert_eq!(port.local.as_deref(), Some("80"));
            assert_eq!(port.admission, None);
            assert_eq!(port.live.as_deref(), Some("81"));
        }
    }

    /// A Service that a Plan created. `scaler` is a field that another manager owns.
    fn created_service(port: u32, creator: &str, scaler: &str) -> Value {
        let entry = |manager: &str, field: &str| {
            json!({
                "manager": manager, "operation": "Update", "apiVersion": "v1",
                "fieldsType": "FieldsV1", "fieldsV1": {"f:spec": {field: {}}}
            })
        };
        let mut object = service(port);
        object["metadata"]["uid"] = json!("uid-1");
        object["metadata"]["resourceVersion"] = json!("7");
        object["metadata"]["managedFields"] =
            json!([entry(creator, "f:ports"), entry("other", scaler)]);
        object
    }

    // Failure mode: every changed object that a Plan created is refused, or a field of another
    // manager looks free to change.
    #[tokio::test]
    async fn only_fields_of_an_own_create_are_taken_and_only_in_a_dry_run() {
        for (creator, kept, state) in [
            ("kubecove", Some("f:type"), ManifestPartState::Available),
            ("kubecove", Some("f:gone"), ManifestPartState::Refused),
            ("kubectl-create", None, ManifestPartState::Refused),
        ] {
            let (cluster, mut handle) = mock_cluster();
            // Dropped at the end, so one more request would fail.
            let answers = async move {
                for _ in 0..2 {
                    let (request, send) = handle.next_request().await.expect("request");
                    let query = request.uri().query().unwrap_or_default();
                    if request.method() == Method::PATCH {
                        assert!(query.contains("dryRun=All"), "{query}");
                        assert!(!query.contains("force=true"), "{query}");
                        send.send_response(json_response(
                            409,
                            json!({
                                "apiVersion": "v1", "kind": "Status", "status": "Failure",
                                "code": 409, "reason": "Conflict", "message": "conflict with a manager",
                                "details": {"causes": [{"reason": "FieldManagerConflict"}]}
                            }),
                        ));
                    } else {
                        let live = created_service(81, creator, "f:type");
                        send.send_response(json_response(200, live));
                    }
                }
                if let Some(kept) = kept {
                    let (request, send) = handle.next_request().await.expect("request");
                    assert_eq!(request.method(), Method::PATCH);
                    let query = request.uri().query().unwrap_or_default();
                    assert!(query.contains("dryRun=All"), "{query}");
                    assert!(query.contains("force=true"), "{query}");
                    let body = request.into_body().collect_bytes().await.unwrap();
                    let body: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(body["metadata"]["uid"], "uid-1");
                    assert_eq!(body["metadata"]["resourceVersion"], "7");
                    send.send_response(json_response(200, created_service(80, creator, kept)));
                }
            };
            let (result, ()) = tokio::join!(
                cluster.scope().run(Box::pin(compare_service(service(80)))),
                answers
            );
            let result = result.unwrap();
            assert_eq!(cluster.intents(), [ClientIntent::Preview]);
            assert_eq!(result.admission.state, state, "{creator} {kept:?}");
            assert_eq!(result.live.state, ManifestPartState::Available);
        }
    }

    #[tokio::test]
    async fn a_secret_or_a_withheld_value_is_never_sent_or_read() {
        let secret = json!({
            "apiVersion": "v1", "kind": "Secret",
            "metadata": {"name": "a"}, "stringData": {"token": "hunter2"}
        });
        let config = json!({
            "apiVersion": "v1", "kind": "ConfigMap",
            "metadata": {"name": "a"}, "data": {"token": "<redacted>"}
        });
        for object in [secret, config] {
            let (cluster, _handle) = mock_cluster();
            let result = cluster
                .scope()
                .run(Box::pin(compare_service(object)))
                .await
                .unwrap();
            assert_eq!(cluster.intents().len(), 0);
            for part in [&result.admission, &result.live] {
                assert_eq!(part.state, ManifestPartState::Withheld);
                assert!(part.reason.is_some());
            }
            assert!(!serde_json::to_string(&result).unwrap().contains("hunter2"));
        }
    }
}
