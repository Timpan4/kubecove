//! The kinds that a manifest Plan can write, whatever its caller checked (ADR 0045).

use super::*;

#[tokio::test(start_paused = true)]
async fn only_a_manifest_plan_is_limited_to_the_manifest_kinds() {
    let lab = Lab::new(&[]);
    for (plan, group, kind, plural, expected) in [
        (
            PlanKind::Manifests,
            "rbac.authorization.k8s.io",
            "ClusterRoleBinding",
            "clusterrolebindings",
            PlanItemReviewState::Blocked,
        ),
        (
            PlanKind::Manifests,
            "argoproj.io",
            "Application",
            "applications",
            PlanItemReviewState::Blocked,
        ),
        (
            PlanKind::Manifests,
            "batch",
            "CronJob",
            "cronjobs",
            PlanItemReviewState::Ready,
        ),
        // GitOps Plans have their own lists.
        (
            PlanKind::GitOpsDefinition,
            "argoproj.io",
            "Application",
            "applications",
            PlanItemReviewState::Ready,
        ),
        (
            PlanKind::GitOpsAdministration,
            "argoproj.io",
            "AppProject",
            "appprojects",
            PlanItemReviewState::Ready,
        ),
    ] {
        let resource = ApiResource {
            group: group.into(),
            version: "v1".into(),
            api_version: format!("{group}/v1"),
            kind: kind.into(),
            plural: plural.into(),
        };
        let mut reviewer = Box::pin(lab.begin(plan, PlanFailurePolicy::Stop)).await;
        Box::pin(reviewer.create(
            &resource,
            false,
            manifest(kind, None, "a"),
            meta(PlanOperation::Create),
        ))
        .await
        .unwrap();
        let preview = lab.complete(reviewer);
        assert_eq!(reviews_of(&preview), [expected], "{plan:?} {kind}");
        assert_eq!(
            preview.review_id.is_some(),
            expected == PlanItemReviewState::Ready
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_manifest_plan_changes_no_kind_that_it_can_only_create() {
    let namespace = object("Namespace", None, "shop");
    let lab = Lab::new(std::slice::from_ref(&namespace));
    let preview = lab
        .label(&[&namespace], PlanKind::Manifests, PlanFailurePolicy::Stop)
        .await;
    assert_eq!(reviews_of(&preview), [PlanItemReviewState::Blocked]);
    assert_eq!(preview.review_id, None);
}
