//! Failure modes of a selection that is out of date or cannot exist.
use super::*;

// Failure mode: the old repository's tag decides the steps after a policy switches repositories.
#[tokio::test]
async fn a_selection_for_an_older_rule_decides_no_later_step() {
    for running in ["1.0.0", "1.1.0"] {
        let mut cluster = source(selected(pushed("1.1.0", LATER)), NEW, LATER)
            .pods(vec![pod("web-1", &format!("{IMAGE}:{running}"))]);
        cluster.objects[1].1["metadata"]["generation"] = json!(2);
        let trace = cluster.trace("ImagePolicy", "apps/web").await;
        let path = only(&trace);
        assert_eq!(
            [0, 1, 3].map(|step| states(path)[step]),
            [State_::Unknown; 3],
            "{path:#?}"
        );
        assert_eq!(path.first_missing, None);
        assert_eq!(value(&path.objects[1], "Selected tag"), "1.1.0");
    }
}

#[tokio::test]
async fn a_policy_api_that_is_not_installed_is_a_missing_selection() {
    for (kind, id) in [
        ("ImageRepository", "apps/web"),
        ("ImageUpdateAutomation", "apps/updates"),
    ] {
        let mut cluster = selected(pushed("1.1.0", LATER));
        cluster.objects.remove(1);
        cluster.kinds.retain(|known| known.kind != "ImagePolicy");
        let trace = cluster.trace(kind, id).await;
        let path = only(&trace);
        assert_eq!(path.first_missing, Some(Kind::Selection), "{path:#?}");
        assert_eq!(
            path.steps[0].message,
            "ImagePolicy is not installed in this cluster."
        );
    }
}
