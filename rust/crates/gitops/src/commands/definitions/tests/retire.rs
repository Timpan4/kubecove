use super::*;
use DefinitionRetirementMode::{Cascade, Orphan};

const FINALIZER: &str = "resources-finalizer.argocd.argoproj.io";

fn application(finalizers: &[&str]) -> Value {
    let mut live = definition("Application", "web", &app_spec("tenant-a"));
    live["metadata"]["finalizers"] = json!(finalizers);
    live["status"] = json!({ "resources": [
        { "group": "apps", "version": "v1", "kind": "Deployment", "namespace": "tenant-a", "name": "web" },
    ] });
    live
}

#[tokio::test(start_paused = true)]
async fn the_finalizer_changes_in_its_own_review_before_the_application_goes() {
    for (mode, before, after) in [
        (
            Orphan,
            vec![FINALIZER, "example.com/keep"],
            vec!["example.com/keep"],
        ),
        (Cascade, vec![], vec![FINALIZER]),
    ] {
        let live = application(&before);
        let path = path_of(&live);
        let lab = Lab::new(std::slice::from_ref(&live));
        let request = retirement(&live, mode);
        let preview = lab.preview(&request).await.unwrap();
        assert_eq!(effects(&preview), ["Unchanged Deployment web"]);
        assert_eq!(preview.steps.len(), 2);
        assert_eq!(lab.apply(&request).await, [format!("PATCH {path}")]);
        assert_eq!(
            lab.cluster().objects[&path]["metadata"]["finalizers"],
            json!(after)
        );

        let preview = lab.preview(&request).await.unwrap();
        let effect = if mode == Orphan {
            "Preserved"
        } else {
            "Removed"
        };
        assert_eq!(effects(&preview), [format!("{effect} Deployment web")]);
        assert_eq!(
            lab.apply(&request).await,
            [format!("PATCH {path}"), format!("DELETE {path}")]
        );
    }
}

#[tokio::test(start_paused = true)]
async fn an_application_set_is_orphaned_with_the_kubernetes_policy() {
    let set = definition("ApplicationSet", "tenants", &json!({ "generators": [] }));
    let mut child = application(&[FINALIZER]);
    child["metadata"]["ownerReferences"] = json!([{
        "apiVersion": "argoproj.io/v1alpha1", "kind": "ApplicationSet", "name": "tenants",
        "uid": "ApplicationSet-tenants", "controller": true,
    }]);
    for (mode, effect, policy) in [
        (Cascade, "Removed", "Background"),
        (Orphan, "Preserved", "Orphan"),
    ] {
        let lab = Lab::new(&[set.clone(), child.clone()]);
        let request = retirement(&set, mode);
        let preview = lab.preview(&request).await.unwrap();
        assert_eq!(effects(&preview), [format!("{effect} Application web")]);
        let plan = lab
            .review(&request, &preview.target_digest)
            .await
            .unwrap()
            .plan;
        assert!(
            plan.notices
                .iter()
                .any(|text| text.starts_with(&format!("{mode:?}: ")))
        );
        assert!(
            !plan
                .notices
                .iter()
                .any(|text| text.contains("stores the definition"))
        );
        let prefix = if mode == Orphan {
            "Kept: Application "
        } else {
            "Removed: Application "
        };
        assert!(
            plan.notices
                .iter()
                .any(|text| text.starts_with(prefix) && text.ends_with("/web"))
        );
        let retirement = preview.retirement.unwrap();
        assert_eq!(retirement.outcomes.len(), 2);
        assert!(!retirement.outcomes[0].complete, "Delete=false is not read");
        lab.apply(&request).await;
        assert_eq!(
            lab.cluster().writes[0].1["propagationPolicy"],
            json!(policy)
        );
    }
}

#[tokio::test]
async fn a_child_without_a_report_leaves_the_retirement_partial() {
    let mut set = definition("ApplicationSet", "tenants", &json!({ "generators": [] }));
    set["metadata"]["finalizers"] = json!([FINALIZER]);
    let mut child = application(&[FINALIZER]);
    child.as_object_mut().unwrap().remove("status");
    child["metadata"]["ownerReferences"] = json!([{
        "apiVersion": "argoproj.io/v1alpha1", "kind": "ApplicationSet", "name": "tenants",
        "uid": "ApplicationSet-tenants", "controller": true,
    }]);
    let lab = Lab::new(&[set.clone(), child.clone()]);
    let request = retirement(&set, Cascade);
    let preview = lab.preview(&request).await.unwrap();
    let messages: Vec<_> = preview
        .partial
        .iter()
        .map(|partial| (partial.message.as_str(), partial.object.as_ref().unwrap()))
        .collect();
    assert_eq!(messages.len(), 1);
    assert_eq!(
        messages[0].0,
        "Argo CD has not reported what Application argocd/web delivered."
    );
    assert_eq!(messages[0].1.name, "web");
    assert!(!preview.retirement.unwrap().outcomes[0].complete);
    assert!(
        preview.issues[0]
            .message
            .contains("can have its own policy")
    );

    // The report arrives, so the user has to read the preview again.
    child["status"] = application(&[])["status"].clone();
    lab.add(child);
    lab.review(&request, &preview.target_digest)
        .await
        .unwrap_err();
    assert_eq!(lab.written(), [] as [std::string::String; 0]);
}

#[tokio::test]
async fn blocks_a_way_that_the_controller_would_not_follow() {
    let mut keeps = definition(
        "ApplicationSet",
        "tenants",
        &json!({ "syncPolicy": { "applicationsSync": "create-only" } }),
    );
    let mut reversed = definition(
        "ApplicationSet",
        "tenants",
        &json!({ "strategy": { "deletionOrder": "reverse" } }),
    );
    for set in [&mut keeps, &mut reversed] {
        set["metadata"]["finalizers"] = json!([FINALIZER]);
    }
    let in_use = project();
    let user = definition("Application", "web", &app_spec("tenant-a"));
    for (live, mode, reason) in [
        (keeps, Cascade, "The policy create-only"),
        (reversed, Orphan, "The deletion order Reverse"),
        (in_use, Cascade, "1 Applications still use this AppProject"),
    ] {
        let lab = Lab::new(&[live.clone(), user.clone()]);
        let request = retirement(&live, mode);
        let preview = lab.preview(&request).await.unwrap();
        let blocked = preview.direct_blocked_reason.unwrap();
        assert!(blocked.starts_with(reason), "{blocked}");
        let error = lab
            .review(&request, &preview.target_digest)
            .await
            .unwrap_err();
        assert_eq!(error.message, blocked);
        assert_eq!(lab.written(), [] as [std::string::String; 0]);
    }
}
