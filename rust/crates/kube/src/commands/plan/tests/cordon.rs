use super::*;

#[tokio::test(start_paused = true)]
async fn admission_cannot_undo_a_cordon_and_allow_evictions() {
    let (node, only) = (object("Node", None, "n1"), pod("a"));
    let undo = json!({"spec": {"unschedulable": false}});
    for phase in ["review", "recheck", "apply"] {
        let lab = Lab::new(&[node.clone(), only.clone()]);
        if phase == "review" {
            lab.api().webhook = Some(undo.clone());
        }
        let preview = drain(&lab, Some(&node), &[&only], PlanFailurePolicy::Continue).await;
        if phase == "review" {
            assert_eq!(preview.items[0].review, PlanItemReviewState::Blocked);
            assert!(preview.review_id.is_none());
            continue;
        }
        if phase == "recheck" {
            lab.api().webhook = Some(undo.clone());
        } else {
            lab.api().live_webhook = Some(undo.clone());
        }
        let run = lab.run(&preview).await;
        assert_eq!(outcomes(&run), [Outcome::Failed, Outcome::NotStarted]);
        assert_eq!(lab.api().writes.len(), usize::from(phase == "apply"));
    }
}
