use super::topology_collection::pod_input;
use crate::models::TopologyUsage;

#[test]
fn config_and_secret_references_are_namespaced_deduplicated_and_value_free() {
    let pod = serde_json::from_value(serde_json::json!({
        "metadata":{"namespace":"shop","name":"api"},
        "spec":{"containers":[{"name":"web","envFrom":[{"configMapRef":{"name":"shared"}}],
           "env":[{"name":"FOO","value":"never-send-me"},{"name":"BAR","valueFrom":{"configMapKeyRef":{"name":"shared","key":"private-key"}}}]}],
           "volumes":[{"name":"settings","projected":{"sources":[{"secret":{"name":"auth"}}]}}]}
    })).unwrap();
    let input = pod_input("local", pod, chrono::Utc::now());
    assert_eq!(input.references.len(), 2);
    assert!(
        input
            .references
            .iter()
            .any(|r| r.target == "local:v1:ConfigMap:shop:shared"
                && r.usage == TopologyUsage::Environment)
    );
    assert!(
        input
            .references
            .iter()
            .any(|r| r.target == "local:v1:Secret:shop:auth" && r.usage == TopologyUsage::Files)
    );
    let payload = serde_json::to_string(&input.references).unwrap();
    assert!(!payload.contains("never-send-me") && !payload.contains("private-key"));
}

#[test]
fn operator_owner_without_controller_flag_is_unambiguous_only_when_alone() {
    let owner = serde_json::json!({"apiVersion":"example.com/v1","kind":"Store","name":"orders","uid":"store-uid"});
    let mut meta = serde_json::from_value(serde_json::json!({"ownerReferences":[owner]})).unwrap();
    let resolve = |m: &k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta| {
        super::topology::topology_owner(m).map(|reference| reference.uid)
    };
    assert_eq!(resolve(&meta).as_deref(), Some("store-uid"));
    let refs = meta.owner_references.as_mut().unwrap();
    let mut second = refs[0].clone();
    second.uid = "other-uid".into();
    refs.push(second);
    assert_eq!(resolve(&meta), None);
    meta.owner_references.as_mut().unwrap()[1].controller = Some(true);
    assert_eq!(resolve(&meta).as_deref(), Some("other-uid"));
}
