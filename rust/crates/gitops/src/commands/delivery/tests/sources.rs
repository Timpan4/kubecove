//! Failure modes covered: a revision that may be of a replaced source read as one of the current
//! source, or called earlier without proof.
use super::*;

#[tokio::test]
async fn a_revision_that_may_be_of_an_earlier_source_is_named_as_such() {
    let mut trace = trace_pod(cluster(), None).await;
    let mut read = controller(DeliveryState::Delivered, "1.0.0", "1.0.0");
    read.provider = DeliveryProvider::Argo;
    // Only the available revision is of a source in the spec.
    read.revisions[1].source_index = Some(0);
    trace.controllers = vec![read];
    let mut summary = |applied: &str, available: &str| {
        trace.controllers[0].revisions[0].value = applied.into();
        trace.controllers[0].revisions[1].value = available.into();
        verdict::conclude(&mut trace);
        trace.summary.clone()
    };
    assert!(summary("1.0.0", "1.0.0").ends_with(
        "last applied 1.0.0, which may be from an earlier source. It found nothing to sync at 1.0.0."
    ));
    assert!(summary(A, A).ends_with(
        "last applied main@sha1:aaaaaaa, which may be from an earlier source. It found nothing to sync at main@sha1:aaaaaaa."
    ));
}
