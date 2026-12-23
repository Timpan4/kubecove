//! Failure modes: a refused read shown as a missing object, a volume held by
//! another claim shown as bound, a wrong or finished Pod counted as a consumer,
//! a stale object's Event used as a cause, and an unproven cause stated as fact.
use super::*;
use crate::commands::FixedClusterAccess;
use crate::models::{StorageBinding, StorageSeverity};
use http::{Request, Response};
use kube::client::Body;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const CLAIM: &str = "/api/v1/namespaces/shop/persistentvolumeclaims/data";
const VOLUME: &str = "/api/v1/persistentvolumes/pv-1";
const CLASS: &str = "/apis/storage.k8s.io/v1/storageclasses/fast";
const CLASSES: &str = "/apis/storage.k8s.io/v1/storageclasses";
const PODS: &str = "/api/v1/namespaces/shop/pods";
const POD: &str = "/api/v1/namespaces/shop/pods/web";

/// Answers GETs by path. `Value::Null` refuses the path with 403, and an
/// unlisted path answers 404 (or an empty list for Pods and Events).
#[derive(Default)]
struct Cluster {
    objects: HashMap<String, Value>,
    /// Events by the `involvedObject.kind` their list selects.
    events: Vec<Value>,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Cluster {
    fn with(mut self, path: &str, object: Value) -> Self {
        self.objects.insert(path.into(), object);
        self
    }

    fn event(mut self, kind: &str, name: &str, uid: &str, reason: &str, message: &str) -> Self {
        self.events.push(json!({
            "apiVersion": "v1", "kind": "Event",
            "metadata": {"name": format!("e{}", self.events.len()), "namespace": "shop"},
            "involvedObject": {"kind": kind, "name": name, "uid": uid,
                "namespace": if kind == "PersistentVolume" { Value::Null } else { json!("shop") }},
            "type": "Warning", "reason": reason, "message": message,
            "reportingComponent": "controller", "lastTimestamp": "2026-10-01T00:00:00Z"
        }));
        self
    }

    async fn diagnose(
        self,
        kind: &str,
        name: &str,
        uid: Option<&str>,
    ) -> Result<StorageDiagnosis, AppError> {
        let service = tower::service_fn(move |request: Request<Body>| {
            assert_eq!(request.method(), http::Method::GET);
            let path = request.uri().path().to_owned();
            let query = request.uri().query().unwrap_or_default().to_owned();
            self.requests.lock().unwrap().push(path.clone());
            let list = |items: Vec<Value>| json!({"metadata": {}, "items": items});
            let (status, body) = match self.objects.get(&path) {
                Some(Value::Null) => (
                    403,
                    json!({"kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure", "message": "forbidden", "reason": "Forbidden", "code": 403}),
                ),
                Some(object) => (200, object.clone()),
                None if path.ends_with("/events") => {
                    let selected = |event: &Value| {
                        let kind = event["involvedObject"]["kind"].as_str().unwrap();
                        ["%2C", "%26", "&", ","].iter().any(|end| {
                            query.contains(&format!("involvedObject.kind%3D{kind}{end}"))
                        })
                    };
                    (
                        200,
                        list(
                            self.events
                                .iter()
                                .filter(|e| selected(e))
                                .cloned()
                                .collect(),
                        ),
                    )
                }
                None if path == PODS => (200, list(vec![])),
                None => (
                    404,
                    json!({"kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure", "message": "not found", "reason": "NotFound", "code": 404}),
                ),
            };
            let response = Response::builder()
                .status(status)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string().into_bytes()))
                .unwrap();
            async move { Ok::<_, std::convert::Infallible>(response) }
        });
        let access = FixedClusterAccess::new(Client::new(service, "default")).access();
        Box::pin(storage_diagnosis_from(
            &access,
            "east".into(),
            kind,
            name,
            "shop",
            uid,
        ))
        .await
    }

    async fn claim(self) -> StorageClaimDiagnosis {
        let mut diagnosis = self
            .diagnose("PersistentVolumeClaim", "data", Some("claim-uid"))
            .await
            .unwrap();
        assert_eq!(diagnosis.cluster, "east");
        assert_eq!(diagnosis.claims.len(), 1);
        diagnosis.claims.remove(0)
    }
}

fn claim(phase: &str, spec: Value) -> Value {
    let mut spec = spec;
    spec["accessModes"] = json!(["ReadWriteOnce"]);
    spec["volumeMode"] = json!("Filesystem");
    spec["resources"] = json!({"requests": {"storage": "10Gi"}});
    json!({"apiVersion": "v1", "kind": "PersistentVolumeClaim",
        "metadata": {"name": "data", "namespace": "shop", "uid": "claim-uid"},
        "spec": spec, "status": {"phase": phase}})
}

fn bound() -> Value {
    let mut value = claim(
        "Bound",
        json!({"volumeName": "pv-1", "storageClassName": "fast"}),
    );
    value["status"]["capacity"] = json!({"storage": "10Gi"});
    value["status"]["accessModes"] = json!(["ReadWriteOnce"]);
    value
}

fn volume(claim_ref: Value) -> Value {
    json!({"apiVersion": "v1", "kind": "PersistentVolume",
        "metadata": {"name": "pv-1", "uid": "pv-uid"},
        "spec": {"capacity": {"storage": "10Gi"}, "claimRef": claim_ref,
            "persistentVolumeReclaimPolicy": "Retain"},
        "status": {"phase": "Bound"}})
}

fn own_ref(uid: &str) -> Value {
    json!({"namespace": "shop", "name": "data", "uid": uid})
}

fn class(mode: &str, provisioner: &str) -> Value {
    json!({"apiVersion": "storage.k8s.io/v1", "kind": "StorageClass",
        "metadata": {"name": "fast", "uid": "class-uid"},
        "provisioner": provisioner, "volumeBindingMode": mode, "allowVolumeExpansion": true})
}

fn pod(name: &str, phase: &str, volumes: Value) -> Value {
    json!({"apiVersion": "v1", "kind": "Pod",
        "metadata": {"name": name, "namespace": "shop", "uid": format!("{name}-uid")},
        "spec": {"containers": [], "volumes": volumes}, "status": {"phase": phase}})
}

fn mounts(claim: &str) -> Value {
    json!([{"name": "store", "persistentVolumeClaim": {"claimName": claim}}])
}

fn pods(items: Value) -> Value {
    json!({"metadata": {}, "items": items})
}

fn titles(claim: &StorageClaimDiagnosis) -> Vec<&str> {
    claim
        .findings
        .iter()
        .map(|item| item.title.as_str())
        .collect()
}

fn value<'a>(rows: &'a [crate::models::ResourceDetailRow], label: &str) -> &'a str {
    &rows
        .iter()
        .find(|row| row.label == label)
        .unwrap_or_else(|| panic!("no {label} in {rows:?}"))
        .value
}

#[tokio::test]
async fn bound_claim_is_verified_both_ways_with_its_consumers() {
    let cluster = Cluster::default()
        .with(CLAIM, bound())
        .with(VOLUME, volume(own_ref("claim-uid")))
        .with(CLASS, class("Immediate", "csi.example"))
        .with(
            PODS,
            pods(json!([
                pod("web", "Running", mounts("data")),
                pod("other", "Running", mounts("data-2")),
                pod(
                    "plain",
                    "Running",
                    json!([{"name": "data", "emptyDir": {}}])
                ),
            ])),
        );
    let result = cluster.claim().await;
    assert_eq!(result.binding, StorageBinding::Verified);
    assert!(result.findings.is_empty(), "{:?}", result.findings);
    assert!(result.unknown.is_empty(), "{:?}", result.unknown);
    assert_eq!(value(&result.configured, "Requested"), "10Gi");
    assert_eq!(value(&result.configured, "Volume reclaim policy"), "Retain");
    assert_eq!(value(&result.configured, "Class reclaim policy"), "Delete");
    assert_eq!(value(&result.observed, "Actual capacity"), "10Gi");
    let names: Vec<_> = result
        .consumers
        .iter()
        .map(|pod| pod.object.name.as_str())
        .collect();
    assert_eq!(names, ["web"]);
}

#[tokio::test]
async fn denied_volume_and_class_reads_are_unknown_never_missing() {
    let result = Cluster::default()
        .with(CLAIM, bound())
        .with(VOLUME, Value::Null)
        .with(CLASS, Value::Null)
        .with(PODS, Value::Null)
        .claim()
        .await;
    assert_eq!(result.binding, StorageBinding::Unverified);
    assert_eq!(
        result.volume.as_ref().unwrap().state,
        StorageReadState::Denied
    );
    assert_eq!(
        result.storage_class.as_ref().unwrap().state,
        StorageReadState::Denied
    );
    assert_eq!(result.consumers_state, StorageReadState::Denied);
    assert!(result.findings.is_empty(), "{:?}", result.findings);
    for label in [
        "PersistentVolume pv-1",
        "StorageClass fast",
        "Pods using the claim",
    ] {
        assert!(value(&result.unknown, label).starts_with("Permission denied"));
    }
}

#[tokio::test]
async fn volume_of_another_claim_is_a_mismatch() {
    for (reference, binding, title) in [
        (
            own_ref("older-uid"),
            StorageBinding::Mismatch,
            "The volume belongs to another claim",
        ),
        (
            json!({"namespace": "blog", "name": "data", "uid": "claim-uid"}),
            StorageBinding::Mismatch,
            "The volume belongs to another claim",
        ),
        (
            json!({"namespace": "shop", "name": "data"}),
            StorageBinding::Reserved,
            "The volume does not confirm the binding",
        ),
        (
            Value::Null,
            StorageBinding::Unclaimed,
            "The volume does not confirm the binding",
        ),
    ] {
        let result = Cluster::default()
            .with(CLAIM, bound())
            .with(VOLUME, volume(reference))
            .with(CLASS, class("Immediate", "csi.example"))
            .claim()
            .await;
        assert_eq!(result.binding, binding);
        assert_eq!(titles(&result), [title]);
        assert_eq!(result.findings[0].next.as_ref().unwrap().name, "pv-1");
    }
}

#[tokio::test]
async fn first_consumer_ignores_finished_pods_and_admits_unlisted_ones() {
    let pending = || claim("Pending", json!({"storageClassName": "fast"}));
    let waiting = || {
        Cluster::default()
            .with(CLAIM, pending())
            .with(CLASS, class("WaitForFirstConsumer", "csi.example"))
    };

    let finished = waiting()
        .with(PODS, pods(json!([pod("job", "Succeeded", mounts("data"))])))
        .claim()
        .await;
    assert_eq!(titles(&finished), ["Waiting for a first consumer"]);
    assert_eq!(finished.findings[0].severity, StorageSeverity::Info);
    assert_eq!(finished.consumers.len(), 1);

    let denied = waiting().with(PODS, Value::Null).claim().await;
    assert!(
        denied.findings[0].detail.contains("unknown"),
        "{:?}",
        denied.findings
    );

    let unscheduled = waiting()
        .with(PODS, pods(json!([pod("web", "Pending", mounts("data"))])))
        .event(
            "Pod",
            "web",
            "web-uid",
            "FailedScheduling",
            "node(s) had volume node affinity conflict",
        )
        .event(
            "Pod",
            "web",
            "web-uid",
            "BackOff",
            "restarting failed container",
        )
        .claim()
        .await;
    assert_eq!(titles(&unscheduled), ["Waiting for a Pod to be scheduled"]);
    assert!(unscheduled.findings[0].detail.contains("affinity conflict"));
    assert_eq!(unscheduled.findings[0].next.as_ref().unwrap().name, "web");
    assert_eq!(
        unscheduled.events.len(),
        1,
        "an unrelated Pod warning was kept"
    );
}

#[tokio::test]
async fn pending_claim_names_its_class_problem() {
    let named = || claim("Pending", json!({"storageClassName": "fast"}));
    let missing = Cluster::default().with(CLAIM, named()).claim().await;
    assert_eq!(titles(&missing), ["The StorageClass does not exist"]);

    let denied = Cluster::default()
        .with(CLAIM, named())
        .with(CLASS, Value::Null)
        .claim()
        .await;
    assert_eq!(titles(&denied), ["Pending for an unknown reason"]);

    let unset = || claim("Pending", json!({}));
    let mut other = class("Immediate", "csi.example");
    let none = Cluster::default()
        .with(CLAIM, unset())
        .with(CLASSES, pods(json!([other.clone()])))
        .claim()
        .await;
    assert_eq!(titles(&none), ["No default StorageClass"]);

    other["metadata"]["annotations"] =
        json!({"storageclass.kubernetes.io/is-default-class": "true"});
    let default = Cluster::default()
        .with(CLAIM, unset())
        .with(CLASSES, pods(json!([other])))
        .claim()
        .await;
    assert_eq!(titles(&default), ["Waiting for the default StorageClass"]);

    let hidden = Cluster::default()
        .with(CLAIM, unset())
        .with(CLASSES, Value::Null)
        .claim()
        .await;
    assert_eq!(titles(&hidden), ["Pending for an unknown reason"]);
    assert!(value(&hidden.unknown, "Default StorageClass").starts_with("Permission denied"));

    let disabled = Cluster::default()
        .with(CLAIM, claim("Pending", json!({"storageClassName": ""})))
        .claim()
        .await;
    assert_eq!(titles(&disabled), ["Waiting for an existing volume"]);
}

#[tokio::test]
async fn provisioning_failure_uses_only_events_of_this_claim() {
    let base = || {
        Cluster::default()
            .with(CLAIM, claim("Pending", json!({"storageClassName": "fast"})))
            .with(CLASS, class("Immediate", "csi.example"))
    };
    let failed = base()
        .event(
            "PersistentVolumeClaim",
            "data",
            "claim-uid",
            "ProvisioningFailed",
            "quota exceeded, password=hunter2",
        )
        .claim()
        .await;
    assert_eq!(titles(&failed), ["Provisioning failed"]);
    assert!(failed.findings[0].detail.contains("quota exceeded"));
    assert!(!format!("{failed:?}").contains("hunter2"));

    let stale = base()
        .event(
            "PersistentVolumeClaim",
            "data",
            "older-uid",
            "ProvisioningFailed",
            "quota exceeded",
        )
        .claim()
        .await;
    assert_eq!(titles(&stale), ["Waiting for the provisioner"]);
    assert!(stale.events.is_empty());

    let unmatched = Cluster::default()
        .with(CLAIM, claim("Pending", json!({"storageClassName": ""})))
        .event(
            "PersistentVolumeClaim",
            "data",
            "claim-uid",
            "FailedBinding",
            "no persistent volumes available",
        )
        .claim()
        .await;
    assert_eq!(titles(&unmatched), ["No matching volume"]);
}

#[tokio::test]
async fn lost_claim_separates_a_deleted_volume_from_a_hidden_one() {
    let mut lost = bound();
    lost["status"]["phase"] = json!("Lost");
    let gone = Cluster::default().with(CLAIM, lost.clone()).claim().await;
    assert_eq!(gone.binding, StorageBinding::VolumeMissing);
    assert_eq!(gone.findings[0].title, "The claim lost its volume");
    assert!(gone.findings[0].detail.contains("does not exist"));

    let hidden = Cluster::default()
        .with(CLAIM, lost)
        .with(VOLUME, Value::Null)
        .claim()
        .await;
    assert!(hidden.findings[0].detail.contains("unknown"));
}

#[tokio::test]
async fn resize_conditions_and_unmet_requests_are_explained() {
    let resized = |status: Value| {
        let mut value = bound();
        value["spec"]["resources"]["requests"]["storage"] = json!("20Gi");
        for (key, item) in status.as_object().unwrap() {
            value["status"][key] = item.clone();
        }
        Cluster::default()
            .with(CLAIM, value)
            .with(VOLUME, volume(own_ref("claim-uid")))
            .with(CLASS, class("Immediate", "csi.example"))
            .with(PODS, pods(json!([pod("web", "Running", mounts("data"))])))
    };
    let pending =
        resized(json!({"conditions": [{"type": "FileSystemResizePending", "status": "True"}]}))
            .claim()
            .await;
    assert_eq!(titles(&pending), ["File system resize pending"]);
    assert_eq!(pending.findings[0].next.as_ref().unwrap().name, "web");

    let cleared = resized(json!({"conditions": [{"type": "Resizing", "status": "False"}]}))
        .claim()
        .await;
    assert_eq!(titles(&cleared), ["The volume is smaller than requested"]);

    // 10Gi is larger than 10G, so mixed units must not read as unmet.
    let mut larger = bound();
    larger["spec"]["resources"]["requests"]["storage"] = json!("10G");
    let met = Cluster::default()
        .with(CLAIM, larger)
        .with(VOLUME, volume(own_ref("claim-uid")))
        .with(CLASS, class("Immediate", "csi.example"))
        .claim()
        .await;
    assert!(met.findings.is_empty(), "{:?}", met.findings);
}

#[tokio::test]
async fn pod_diagnosis_covers_ephemeral_missing_and_denied_claims() {
    let volumes = json!([
        {"name": "scratch", "ephemeral": {"volumeClaimTemplate": {"spec": {}}}},
        {"name": "store", "persistentVolumeClaim": {"claimName": "gone"}},
        {"name": "again", "persistentVolumeClaim": {"claimName": "gone"}},
        {"name": "secret", "persistentVolumeClaim": {"claimName": "hidden"}},
    ]);
    let scratch = "/api/v1/namespaces/shop/persistentvolumeclaims/web-scratch";
    let mut owned = claim("Pending", json!({"storageClassName": "fast"}));
    owned["metadata"]["name"] = json!("web-scratch");
    for (owner, conflict) in [("web-uid", false), ("older-uid", true)] {
        owned["metadata"]["ownerReferences"] = json!([{"apiVersion": "v1", "kind": "Pod", "name": "web", "uid": owner, "controller": true}]);
        let result = Cluster::default()
            .with(POD, pod("web", "Pending", volumes.clone()))
            .with(PODS, Value::Null)
            .with(scratch, owned.clone())
            .with(CLASS, class("WaitForFirstConsumer", "csi.example"))
            .with(
                "/api/v1/namespaces/shop/persistentvolumeclaims/hidden",
                Value::Null,
            )
            .diagnose("Pod", "web", Some("web-uid"))
            .await
            .unwrap();
        let states: Vec<_> = result
            .claims
            .iter()
            .map(|item| (item.claim.object.name.as_str(), item.claim.state))
            .collect();
        assert_eq!(
            states,
            [
                ("web-scratch", StorageReadState::Read),
                ("gone", StorageReadState::Missing),
                ("hidden", StorageReadState::Denied),
            ]
        );
        assert!(result.claims[0].consumers[0].ephemeral);
        assert_eq!(
            titles(&result.claims[0]).contains(&"The claim does not belong to its Pod"),
            conflict
        );
        assert_eq!(result.claims[1].consumers[0].volumes, ["store", "again"]);
        assert_eq!(titles(&result.claims[1]), ["The claim does not exist"]);
        assert_eq!(result.claims[2].findings, []);
        assert!(
            value(&result.claims[2].unknown, "PersistentVolumeClaim hidden")
                .starts_with("Permission denied")
        );
    }
}

#[tokio::test]
async fn pod_without_claims_reads_nothing_else_and_replaced_objects_are_refused() {
    let cluster = Cluster::default().with(
        POD,
        pod("web", "Running", json!([{"name": "tmp", "emptyDir": {}}])),
    );
    let requests = cluster.requests.clone();
    let result = cluster.diagnose("Pod", "web", None).await.unwrap();
    assert!(result.claims.is_empty());
    assert_eq!(*requests.lock().unwrap(), [POD]);

    let replaced = Cluster::default()
        .with(CLAIM, bound())
        .diagnose("PersistentVolumeClaim", "data", Some("older-uid"))
        .await;
    assert_eq!(replaced.unwrap_err().kind, AppErrorKind::NotFound);
}

#[tokio::test]
async fn a_partial_pod_list_never_proves_that_no_pod_uses_the_claim() {
    let page = json!({"metadata": {"continue": "more"}, "items": []});
    let result = Cluster::default()
        .with(CLAIM, claim("Pending", json!({"storageClassName": "fast"})))
        .with(CLASS, class("WaitForFirstConsumer", "csi.example"))
        .with(PODS, page)
        .claim()
        .await;
    assert_eq!(result.consumers_state, StorageReadState::Truncated);
    assert!(result.findings[0].detail.contains("unknown"));
}

#[tokio::test]
async fn credentials_in_claim_and_volume_messages_are_redacted() {
    let leak = |source: &str| {
        format!("{source}: Post \"https://csi:fake-pass@array.example\": token=fake-token")
    };
    let mut resizing = bound();
    resizing["status"]["conditions"] = json!([
        {"type": "ControllerResizeError", "status": "True", "message": leak("claim")}
    ]);
    let mut failed = volume(own_ref("claim-uid"));
    failed["status"]["message"] = json!(leak("volume"));
    let result = Cluster::default()
        .with(CLAIM, resizing)
        .with(VOLUME, failed)
        .with(CLASS, class("Immediate", "csi.example"))
        .claim()
        .await;
    assert!(result.findings[0].detail.contains("claim: Post"));
    assert!(value(&result.observed, "Condition ControllerResizeError").contains("claim: Post"));
    assert!(value(&result.observed, "Volume message").contains("volume: Post"));
    let shown = serde_json::to_string(&result).unwrap();
    assert!(!shown.contains("fake-"), "{shown}");
}
