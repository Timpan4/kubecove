//! Failure modes of the objects a Receiver or an Alert names.
use super::*;

// Failure mode: a Provider that a Receiver or an Alert names shows its address, though an opened
// one does not.
#[tokio::test]
async fn a_provider_named_as_a_target_hides_its_address() {
    for (kind, field) in [("Receiver", "resources"), ("Alert", "eventSources")] {
        for name in ["chat", "*"] {
            let mut spec = json!({ "type": "generic" });
            spec[field] = json!([{ "kind": "Provider", "name": name }]);
            let trace = Cluster::new()
                .with(kind, "apps/opened", spec, json!({}))
                .with(
                    "Provider",
                    "apps/chat",
                    json!({ "type": "slack" }),
                    json!({ "conditions": ready("True", "Succeeded", "posts to https://hooks.example.com/services/T0/B0/tokentoken", SELECTED) }),
                )
                .trace(kind, "apps/opened")
                .await;
            assert_eq!(trace.notification.len(), 2, "{trace:#?}");
            let text = serde_json::to_string(&trace).expect("json");
            assert!(!text.contains("tokentoken"), "{kind} {name}: {text}");
            assert!(text.contains("(address hidden)"), "{text}");
        }
    }
}

// Failure mode: an empty first page of a filtered list reads as "nothing matches".
#[tokio::test]
async fn an_empty_partial_page_does_not_prove_that_nothing_matches() {
    for (token, expected) in [
        ("next", DeliveryGapReason::Truncated),
        ("", DeliveryGapReason::Missing),
    ] {
        let mut cluster = Cluster::new().with(
            "Receiver",
            "apps/github",
            json!({ "type": "github", "resources": [
                { "kind": "GitRepository", "name": "*", "matchLabels": { "team": "web" } },
            ] }),
            json!({}),
        );
        let mut page = list(Vec::new());
        page["metadata"]["continue"] = json!(token);
        let path = cluster.collection("GitRepository", "apps");
        cluster.responses.insert(path, page);
        let trace = cluster.trace("Receiver", "apps/github").await;
        let reasons: Vec<_> = trace.gaps.iter().map(|gap| gap.reason).collect();
        assert_eq!(reasons, [expected]);
    }
}
