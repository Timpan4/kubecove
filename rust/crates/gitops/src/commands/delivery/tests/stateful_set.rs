//! When the rollout of a `StatefulSet` counts as complete.
use super::*;

#[tokio::test]
async fn a_partitioned_stateful_set_is_complete_above_its_partition() {
    for (partition, updated, expected) in [
        (1, 2, DeliveryRollout::Complete),
        (1, 1, DeliveryRollout::Progressing),
        (0, 2, DeliveryRollout::Progressing),
    ] {
        let set = json!({
            "spec": {
                "replicas": 3,
                "updateStrategy": { "rollingUpdate": { "partition": partition } },
            },
            "status": {
                "readyReplicas": 3, "updatedReplicas": updated,
                "currentRevision": "1", "updateRevision": "2",
            },
        });
        let trace = trace_pod(standalone("StatefulSet", &set, None), None).await;
        assert_eq!(
            trace.workloads[0].rollout, expected,
            "{partition} {updated}"
        );
    }
}

// Kubernetes leaves `currentRevision` behind when a person deletes the Pods.
#[tokio::test]
async fn an_on_delete_stateful_set_is_complete_once_every_pod_was_replaced() {
    for (updated, ready, expected) in [
        (3, 3, DeliveryRollout::Complete),
        (2, 3, DeliveryRollout::Progressing),
        (3, 2, DeliveryRollout::Progressing),
    ] {
        let set = json!({
            "spec": { "replicas": 3, "updateStrategy": { "type": "OnDelete" } },
            "status": {
                "readyReplicas": ready, "updatedReplicas": updated,
                "currentRevision": "1", "updateRevision": "2",
            },
        });
        let trace = trace_pod(standalone("StatefulSet", &set, None), None).await;
        assert_eq!(trace.workloads[0].rollout, expected, "{updated} {ready}");
    }
}

#[tokio::test]
async fn a_stateful_set_that_rolls_back_is_not_complete_while_a_pod_keeps_the_other_revision() {
    for (updated, expected) in [
        (3, DeliveryRollout::Complete),
        (2, DeliveryRollout::Progressing),
    ] {
        let set = json!({
            "spec": { "replicas": 3 },
            "status": {
                "readyReplicas": 3, "updatedReplicas": updated,
                "currentRevision": "1", "updateRevision": "1",
            },
        });
        let trace = trace_pod(standalone("StatefulSet", &set, None), None).await;
        assert_eq!(trace.workloads[0].rollout, expected, "{updated}");
    }
}
