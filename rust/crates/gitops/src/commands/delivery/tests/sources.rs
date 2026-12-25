//! Failure modes covered: a revision of a replaced source read as one of the current source, and a
//! source called earlier without proof.
use super::*;

#[tokio::test]
async fn a_revision_of_an_earlier_source_is_named_as_such() {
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
        "last applied 1.0.0 from an earlier source. It found nothing to sync at 1.0.0."
    ));
    assert!(summary(A, A).ends_with(
        "last applied main@sha1:aaaaaaa from an earlier source. It found nothing to sync at main@sha1:aaaaaaa."
    ));
}

#[tokio::test]
async fn a_revision_that_may_be_of_a_current_source_is_not_called_earlier() {
    let mut trace = trace_pod(cluster(), None).await;
    let mut read = controller(DeliveryState::Delivered, "1.0.0", "2.0.0");
    read.provider = DeliveryProvider::Argo;
    read.revisions[1].source_index = Some(0);
    // The history has another number of revisions than the spec has sources, and names none.
    let mut unnamed = read.clone();
    unnamed.state = DeliveryState::Unverified;
    // A source was added, or removed, and the one shown first can be unchanged.
    let [mut added, mut removed] = [read.clone(), read];
    let mut second = added.revisions[1].clone();
    second.source_index = Some(1);
    added.revisions.push(second);
    let second = removed.revisions[0].clone();
    removed.revisions.push(second);
    for read in [unnamed, added, removed] {
        trace.controllers = vec![read];
        verdict::conclude(&mut trace);
        assert!(
            trace
                .summary
                .contains("last applied 1.0.0, which may be from an earlier source."),
            "{}",
            trace.summary
        );
    }
}
