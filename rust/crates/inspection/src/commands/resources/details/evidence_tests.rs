use super::*;
use crate::commands::FixedClusterAccess;
use http::{Request, Response};
use kube::{Client, client::Body};
use serde_json::json;

async fn read_details(kind: &str, mut object: Value) -> Value {
    object["apiVersion"] = json!("v1");
    object["kind"] = json!(kind);
    object["metadata"] = json!({
        "name": "sample", "namespace": "default",
        "annotations": {"kubectl.kubernetes.io/last-applied-configuration": "private-manifest"}
    });
    let service = tower::service_fn(move |_: Request<Body>| {
        let body = object.to_string().into_bytes();
        async move { Ok::<_, std::convert::Infallible>(Response::new(Body::from(body))) }
    });
    let access = FixedClusterAccess::new(Client::new(service, "default")).access();
    let details = resource_details_from(
        &access,
        "test".into(),
        kind.into(),
        "sample".into(),
        Some("default".into()),
    )
    .await
    .unwrap();
    let mut wire = serde_json::to_value(details).unwrap();
    // YAML has its own existing editor and disclosure contract.
    wire.as_object_mut().unwrap().remove("yaml");
    assert!(!wire.to_string().contains("private-"));
    wire
}

#[tokio::test]
async fn pod_evidence_keeps_container_identity_and_omits_literals_and_probe_payloads() {
    let details = read_details("Pod", json!({
        "spec": {
            "nodeName": "worker-a",
            "volumes": [{"name": "settings", "configMap": {"name": "sample"}}],
            "initContainers": [
                {"name": "setup", "image": "example/setup", "ports": [{"containerPort": 8000}]},
                {"name": "proxy", "restartPolicy": "Always", "ports": [{"containerPort": 8001}]},
                {"name": "waiting", "restartPolicy": "Always", "ports": [{"containerPort": 8002}]}
            ],
            "containers": [{
                "name": "app", "image": "example/app:v2",
                "ports": [{"containerPort": 8080, "name": "http"}],
                "env": [
                    {"name": "MODE", "value": "private-literal"},
                    {"name": "AUTH", "valueFrom": {"secretKeyRef": {"name": "credentials", "key": "token"}}}
                ],
                "envFrom": [{"configMapRef": {"name": "defaults"}}],
                "livenessProbe": {"exec": {"command": ["private-command"]}},
                "readinessProbe": {"httpGet": {"port": "http", "path": "/private-path", "httpHeaders": [{"name":"Authorization","value":"private-header"}]}},
                "resources": {"requests": {"cpu": "50m"}, "limits": {"memory": "128Mi"}}
            }, {"name": "dns", "ports": [{"containerPort": 53, "protocol": "UDP"}]}]
        },
        "status": {
            "podIP": "10.1.2.3", "conditions": [{"type":"Ready", "status":"True"}],
            "initContainerStatuses": [
                {"name": "proxy", "state": {"running": {}}},
                {"name": "setup", "state": {"terminated": {"exitCode": 0}}},
                {"name": "waiting", "state": {"waiting": {"reason": "CrashLoopBackOff"}}}
            ]
        }
    })).await;
    assert_eq!(
        details["containerPorts"],
        json!([
            {"container":"app","port":8080,"name":"http","protocol":"TCP"},
            {"container":"dns","port":53,"protocol":"UDP"},
            {"container":"proxy","port":8001,"protocol":"TCP"}
        ])
    );
    assert_eq!(details["status"]["conditions"][0]["type"], "Ready");
    let sections = details["detailSections"].to_string();
    for expected in [
        "worker-a",
        "10.1.2.3",
        "example/setup",
        "8000/TCP",
        "8001/TCP",
        "8002/TCP",
        "example/app:v2",
        "8080/TCP",
        "53/UDP",
        "MODE",
        "AUTH",
        "Secret",
        "ConfigMap defaults",
        "settings",
        "Exec",
        "HTTP",
        "50m",
        "128Mi",
    ] {
        assert!(sections.contains(expected), "missing {expected}");
    }
}

#[tokio::test]
async fn config_map_lists_keys_without_previewing_arbitrary_or_binary_data() {
    let details = read_details(
        "ConfigMap",
        json!({
            "data": {
                "LOG_LEVEL": "info", "password": "private-password", "release": "private-release",
                "settings.yaml": "token: private-token", "debug": "private-token",
                "other": "private-opaque", "port": "1".repeat(4096)
            },
            "binaryData": {"archive": "YWJj"}
        }),
    )
    .await;
    let rows = details["detailSections"][0]["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 8);
    assert!(
        rows.iter()
            .any(|row| row["label"] == "LOG_LEVEL" && row["value"] == "info")
    );
    assert!(
        rows.iter()
            .any(|row| row["label"] == "archive" && row["value"] == "Binary")
    );
    assert!(
        rows.iter()
            .filter(|row| row["label"] != "LOG_LEVEL" && row["label"] != "archive")
            .all(|row| row["value"] == "REDACTED")
    );
}

#[tokio::test]
async fn secret_never_receives_config_map_previews() {
    let details = read_details(
        "Secret",
        json!({"stringData":{"LOG_LEVEL":"private-content"}}),
    )
    .await;
    assert!(details.get("detailSections").is_none());
    assert!(details.get("containerPorts").is_none());
}
