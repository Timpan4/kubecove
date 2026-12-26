//! What a review shows, what stops it, and what stops its confirmation.
use super::*;
use crate::commands::{helm::engine::Refusal, helpers::session_scope::SessionScope};
use crate::models::{
    HelmCrdState, HelmSchemaState, PlanItemReviewState as Review, PlanOperation as Op,
};

fn lines(preview: &HelmOperationPreview) -> Vec<(Op, &str, Review)> {
    preview
        .items
        .iter()
        .map(|item| (item.operation, item.target.name.as_str(), item.review))
        .collect()
}

/// A confirmed upgrade after `change` writes nothing and says why.
async fn refused_after(change: impl FnOnce(&Lab), message: &str) {
    let lab = Lab::deployed("ssa");
    let preview = lab.reviewed(upgrade()).await;
    change(&lab);
    let error = lab.refused(&preview).await;
    assert!(error.message.contains(message), "{}", error.message);
    assert_hidden("the refusal", &error.message);
    // The review is spent, also when it was refused.
    let again = lab.start(&preview).await.unwrap_err();
    assert_eq!(again.kind, AppErrorKind::ConfirmationRequired);
    assert_eq!(lab.writes(), Vec::<String>::new());
}

#[tokio::test]
async fn an_upgrade_review_compares_the_new_manifest_with_the_cluster() {
    let lab = Lab::deployed("ssa");
    let preview = lab.reviewed(upgrade()).await;
    assert_eq!(
        lines(&preview),
        [
            (Op::Apply, "settings", Review::Ready),
            (Op::Apply, "credentials", Review::Unchanged),
            (Op::Delete, "retired", Review::Ready),
        ]
    );
    assert_eq!(preview.effect, "Upgrade release apps/web to revision 2.");
    assert_eq!(
        (preview.from_revision, preview.new_revision),
        (Some(1), Some(2))
    );
    assert_eq!(preview.schema, HelmSchemaState::Passed);
    let settings = &preview.items[0];
    assert!(settings.before_yaml.as_ref().unwrap().contains("mode: old"));
    assert!(settings.after_yaml.as_ref().unwrap().contains("mode: new"));
}

#[tokio::test]
async fn a_changed_object_record_connection_or_permission_means_no_write() {
    refused_after(
        |lab| {
            lab.api()
                .edit(SETTINGS, |object| object["data"]["mode"] = json!("other"));
        },
        "ConfigMap apps/settings changed since the review.",
    )
    .await;
    // Another object under the same name, with the same content.
    refused_after(
        |lab| {
            lab.api()
                .edit(RETIRED, |object| object["metadata"]["uid"] = json!("other"));
        },
        "ConfigMap apps/retired changed since the review.",
    )
    .await;
    refused_after(
        |lab| {
            let record = format!("{SECRETS}/{}", record::record_name("web", 1));
            lab.api().edit(&record, |_| {});
        },
        "Release apps/web changed since the review.",
    )
    .await;
    refused_after(
        |lab| lab.record(&stored_release(2, "pending-upgrade", "ssa", &[])),
        "Release apps/web changed since the review.",
    )
    .await;
    refused_after(|lab| lab.access.set_connection_tag("other"), "").await;
    refused_after(
        |lab| lab.api().denied.push("patch configmaps"),
        "Kubernetes denied patch configmaps in apps.",
    )
    .await;
    refused_after(
        |lab| lab.api().denied.push("create secrets"),
        "Kubernetes denied create secrets in apps, and a release record needs it.",
    )
    .await;
    refused_after(
        |lab| {
            let key = format!("PATCH {SETTINGS} dry-run");
            lab.reply(&key, Reply::Status(403, format!("policy: {MARKER}")));
        },
        "policy:",
    )
    .await;
}

#[tokio::test]
async fn a_denied_write_blocks_the_review() {
    let lab = Lab::deployed("ssa");
    lab.api().denied.push("delete configmaps");
    let preview = lab.preview(upgrade()).await.unwrap();
    assert_eq!(preview.review_id, None);
    assert_eq!(preview.items[2].review, Review::Denied);
    assert_eq!(
        preview.blocked_reason.as_deref(),
        Some("ConfigMap apps/retired: Kubernetes denied delete configmaps in apps.")
    );
}

#[tokio::test]
async fn an_object_of_someone_else_is_not_taken_over() {
    let lab = Lab::empty();
    let mut foreign = settings("theirs");
    foreign["metadata"]["namespace"] = json!(NAMESPACE);
    lab.api().insert(foreign);
    let preview = lab.preview(install()).await.unwrap();
    assert_eq!(preview.review_id, None);
    assert_eq!(preview.items[0].review, Review::Blocked);
    assert!(
        preview
            .blocked_reason
            .unwrap()
            .contains("does not belong to this release")
    );
}

#[tokio::test]
async fn the_record_decides_between_server_side_apply_and_a_three_way_patch() {
    let lab = Lab::deployed("ssa");
    lab.reviewed(upgrade()).await;
    assert_eq!(lab.renderer.calls(), ["render", "decode"]);

    let lab = Lab::deployed("csa");
    lab.reviewed(upgrade()).await;
    assert_eq!(lab.renderer.calls(), ["render", "decode", "patch"]);

    // Helm 3 wrote no method.
    let lab = Lab::deployed("");
    lab.reviewed(upgrade()).await;
    assert_eq!(lab.renderer.calls(), ["render", "decode", "patch"]);
}

#[tokio::test]
async fn a_field_that_another_manager_owns_is_never_forced() {
    let lab = Lab::deployed("ssa");
    lab.reply(
        &format!("PATCH {SETTINGS} dry-run"),
        Reply::Status(409, "Apply failed with 1 conflict".into()),
    );
    let preview = lab.preview(upgrade()).await.unwrap();
    assert_eq!(preview.review_id, None);
    assert_eq!(preview.items[0].review, Review::Blocked);
}

#[tokio::test]
async fn unreadable_owner_evidence_is_not_an_empty_owner_list() {
    let lab = Lab::deployed("ssa");
    lab.reply(
        &format!("GET {SETTINGS}"),
        Reply::Status(403, "configmaps is forbidden".into()),
    );
    let state = lab.state().await;
    assert_eq!(state.owners, []);
    let gap = state.owners_gap.unwrap();
    assert!(
        gap.contains("Could not read ConfigMap apps/settings"),
        "{gap}"
    );
}

#[tokio::test]
async fn a_release_of_flux_names_its_source_and_stays_available() {
    let lab = Lab::deployed("ssa");
    lab.api().edit(SETTINGS, |object| {
        object["metadata"]["labels"]["helm.toolkit.fluxcd.io/name"] = json!("web");
        object["metadata"]["labels"]["helm.toolkit.fluxcd.io/namespace"] = json!("flux-system");
    });
    // A HelmRelease that cannot be read keeps the evidence of the labels.
    for path in ["/apis", "/apis/helm.toolkit.fluxcd.io/v2"] {
        for _ in 0..4 {
            lab.reply(&format!("GET {path}"), Reply::Status(403, "denied".into()));
        }
    }
    let state = lab.state().await;
    let [owner] = state.owners.as_slice() else {
        panic!("{:?}", (state.owners, state.owners_gap));
    };
    assert_eq!(owner.object.name, "web");
    assert_eq!(owner.object.namespace.as_deref(), Some("flux-system"));
    assert!(state.owners_gap.is_some());
    let blocked: Vec<_> = state
        .operations
        .iter()
        .filter_map(|entry| entry.blocked_reason.as_deref())
        .collect();
    // The owner blocks nothing. A first revision has nothing to roll back to.
    assert_eq!(blocked, ["This release has no earlier revision."]);
}

#[tokio::test]
async fn an_unfinished_release_can_only_be_uninstalled() {
    let lab = Lab::empty();
    lab.record(&stored_release(1, "pending-upgrade", "ssa", &[]));
    let available: Vec<_> = lab
        .state()
        .await
        .operations
        .into_iter()
        .map(|entry| (entry.operation, entry.available))
        .collect();
    assert_eq!(
        available,
        [
            (HelmOperationKind::Upgrade, false),
            (HelmOperationKind::Rollback, false),
            (HelmOperationKind::Uninstall, true),
        ]
    );
    let error = lab.preview(upgrade()).await.unwrap_err();
    assert!(error.message.contains("unfinished upgrade"));
}

#[tokio::test]
async fn another_revision_than_the_shown_one_is_refused() {
    let lab = Lab::deployed("ssa");
    lab.record(&stored_release(2, "deployed", "ssa", &[]));
    let error = lab.preview(upgrade()).await.unwrap_err();
    assert_eq!(
        error.message,
        "Release apps/web is at revision 2 now. Review it again."
    );
}

#[tokio::test]
async fn a_chart_that_does_not_render_blocks_without_quoting_a_value() {
    let mut lab = Lab::deployed("ssa");
    lab.renderer.refusal = Some((
        Refusal::Schema,
        format!("label: '{MARKER}' is not a number"),
    ));
    let preview = lab.preview(upgrade()).await.unwrap();
    assert_eq!(preview.review_id, None);
    assert_eq!(preview.schema, HelmSchemaState::Failed);
    assert_hidden("a refused preview", &preview);

    lab.renderer.missing_dependency = true;
    let preview = lab.preview(upgrade()).await.unwrap();
    assert_eq!(
        preview.blocked_reason.as_deref(),
        Some(
            "The chart does not contain its dependency common 2.x.x. Package the chart with its dependencies."
        )
    );
    assert_eq!(preview.missing_dependencies.len(), 1);
}

#[tokio::test]
async fn a_refusal_does_not_quote_an_object_that_the_chart_read() {
    let mut lab = Lab::empty();
    let config_map = json!({
        "apiVersion": "v1", "kind": "ConfigMap",
        "metadata": { "name": "legacy" }, "data": { "apiToken": MARKER },
    });
    for object in [credentials(MARKER), config_map] {
        lab.renderer.looked_up = vec![object];
        lab.renderer.refusal = Some((Refusal::Other, format!("unknown user {MARKER} at line 3")));
        let preview = lab.preview(install()).await.unwrap();
        let reason = preview.blocked_reason.as_deref().unwrap();
        assert!(reason.contains("at line 3"), "{reason}");
        assert_hidden("the reason", &preview);
    }
}

#[tokio::test]
async fn an_uninstall_says_what_it_keeps_and_works_without_the_engine() {
    let mut lab = Lab::empty();
    lab.renderer.available = false;
    let mut kept = config_map("kept", "old");
    kept["metadata"]["annotations"]["helm.sh/resource-policy"] = json!("keep");
    let objects = [settings("old"), kept];
    lab.record(&stored_release(1, "deployed", "ssa", &objects));
    for object in objects {
        lab.api().insert(owned(object));
    }
    let preview = lab.reviewed(uninstall()).await;
    assert_eq!(
        lines(&preview),
        [
            (Op::Delete, "settings", Review::Ready),
            (Op::Delete, "kept", Review::Excluded),
        ]
    );
    let notice = preview.notices.join(" ");
    for part in ["CRDs", "keep policy", "PersistentVolumeClaims"] {
        assert!(notice.contains(part), "{notice}");
    }
    assert_eq!(lab.renderer.calls(), Vec::<&str>::new());
}

#[tokio::test]
async fn an_upgrade_leaves_crds_alone_and_an_install_creates_them() {
    let crd = json!({
        "apiVersion": "apiextensions.k8s.io/v1", "kind": "CustomResourceDefinition",
        "metadata": { "name": "schedules.example.test" },
        "spec": {
            "group": "example.test", "scope": "Namespaced",
            "names": { "kind": "Schedule", "plural": "schedules" },
            "versions": [{ "name": "v1" }],
        },
    });
    let mut lab = Lab::deployed("ssa");
    lab.renderer.crds = vec![crd.clone()];
    let preview = lab.reviewed(upgrade()).await;
    assert_eq!(preview.crds[0].state, HelmCrdState::Missing);

    let mut lab = Lab::empty();
    lab.renderer.crds = vec![crd];
    let preview = lab.reviewed(install()).await;
    assert_eq!(preview.crds[0].state, HelmCrdState::Create);
}

#[tokio::test]
async fn another_object_in_the_crds_directory_refuses_the_operation() {
    let binding = json!({
        "apiVersion": "rbac.authorization.k8s.io/v1", "kind": "ClusterRoleBinding",
        "metadata": { "name": "widgets.example.test" },
        "roleRef": { "kind": "ClusterRole", "name": "cluster-admin" },
    });
    for (mut lab, intent) in [(Lab::empty(), install()), (Lab::deployed("ssa"), upgrade())] {
        lab.renderer.crds = vec![json!({
            "apiVersion": "v1", "kind": "List", "items": [binding.clone()],
        })];
        let preview = lab.preview(intent).await.unwrap();
        assert_eq!(preview.review_id, None);
        let reason = preview.blocked_reason.unwrap();
        assert!(
            reason.contains("ClusterRoleBinding widgets.example.test"),
            "{reason}"
        );
        assert_eq!(lab.writes(), Vec::<String>::new());
    }
}

#[test]
fn only_a_crd_passes_the_check_before_its_write() {
    use k8s_openapi::api::core::v1::ConfigMap;
    let write = Write {
        target: objects::Target {
            resource: kube::api::ApiResource::erase::<ConfigMap>(&()),
            namespace: None,
            name: "settings".into(),
        },
        change: write::Change::Create(settings("new")),
        live: None,
        after: None,
        checked: true,
    };
    let reason = crds::refusal(&write).unwrap();
    assert_eq!(
        reason,
        "ConfigMap settings is not a CRD, so it was not created."
    );
}

#[tokio::test]
async fn a_hook_never_deletes_an_object_that_is_not_shown_to_be_from_this_release() {
    let mut hand_made = earlier_migration();
    hand_made["metadata"]
        .as_object_mut()
        .unwrap()
        .retain(|key, _| key == "name" || key == "namespace");
    // Another release can have a hook of this name too.
    let mut unlabeled = earlier_migration();
    unlabeled["metadata"]["labels"] = json!({});
    let mut other = earlier_migration();
    other["metadata"]["labels"]["app.kubernetes.io/instance"] = json!("api");
    for object in [hand_made, unlabeled, other] {
        let mut lab = Lab::deployed("ssa");
        lab.renderer.hooks = vec![migration("pre-upgrade", &[])];
        lab.api().insert(object);
        let preview = lab.preview(upgrade()).await.unwrap();
        assert_eq!(preview.review_id, None);
        let reason = preview.blocked_reason.unwrap();
        assert!(
            reason.contains("Job apps/migrate already exists"),
            "{reason}"
        );
    }
}

#[tokio::test]
async fn a_recorded_hook_that_names_another_release_is_not_deleted() {
    for labels in [
        json!({ "app.kubernetes.io/instance": "api" }),
        json!({ "release": "api" }),
    ] {
        let mut lab = Lab::deployed("ssa");
        lab.renderer.hooks = vec![migration("pre-upgrade", &[])];
        lab.left_behind(labels);
        let preview = lab.preview(upgrade()).await.unwrap();
        assert_eq!(preview.review_id, None);
        let reason = preview.blocked_reason.unwrap();
        assert!(
            reason.contains("Job apps/migrate already exists"),
            "{reason}"
        );
    }
}

#[tokio::test]
async fn a_hook_object_that_loses_its_marks_after_the_review_means_no_write() {
    let mut lab = Lab::deployed("ssa");
    lab.renderer.hooks = vec![migration("pre-upgrade", &[])];
    lab.api().insert(earlier_migration());
    let preview = lab.reviewed(upgrade()).await;
    lab.api().edit(&format!("{JOBS}/migrate"), |object| {
        object["metadata"]["labels"] = json!({});
    });
    let error = lab.refused(&preview).await;
    assert!(
        error.message.contains("Job apps/migrate changed"),
        "{}",
        error.message
    );
}

#[tokio::test]
async fn a_rollback_takes_over_an_unfinished_release_only_after_the_longest_operation() {
    const HOUR: Duration = Duration::from_hours(1);
    async fn reason(lab: &Lab) -> Option<String> {
        let mut operations = lab.state().await.operations.into_iter();
        operations
            .find(|entry| entry.operation == HelmOperationKind::Rollback)
            .unwrap()
            .blocked_reason
    }
    let lab = Lab::empty();
    lab.record(&stored_release(1, "deployed", "ssa", &[]));
    let mut unfinished = stored_release(2, "pending-upgrade", "ssa", &[]);
    // Without a time from Kubernetes its age is not known.
    lab.record(&unfinished);
    assert!(reason(&lab).await.unwrap().contains("not known since when"));

    lab.record_since(&unfinished, Some(HOUR / 2));
    assert!(reason(&lab).await.unwrap().contains("possible after"));
    let error = lab.preview(rollback(1, 2)).await.unwrap_err();
    assert!(error.message.contains("possible after"));

    lab.record_since(&unfinished, Some(HOUR + HOUR / 60));
    assert_eq!(reason(&lab).await, None);

    // Each hook can add its own waits.
    unfinished["hooks"] = json!([migration("pre-upgrade", &[])]);
    lab.record_since(&unfinished, Some(HOUR + HOUR / 60));
    assert!(reason(&lab).await.unwrap().contains("possible after"));

    lab.record_since(&unfinished, Some(HOUR * 2));
    let target = target();
    let records = RecordStore::new(&lab.client, HelmStorageKind::Secret, &target)
        .list()
        .await
        .unwrap();
    let blocks =
        |active| state::history_blocks(HelmOperationKind::Rollback, &records, &target, active);
    assert_eq!(blocks(false), None);
    assert!(blocks(true).unwrap().contains("this session"));
}

#[tokio::test]
async fn a_release_that_contradicts_its_storage_object_cannot_be_changed() {
    let lab = Lab::deployed("ssa");
    let mut copied = stored_release(1, "deployed", "ssa", &[]);
    copied["namespace"] = json!("elsewhere");
    lab.record(&copied);
    let state = lab.state().await;
    assert_eq!(state.current_revision, Some(1));
    assert!(state.operations.iter().all(|entry| {
        entry
            .blocked_reason
            .as_ref()
            .is_some_and(|reason| reason.contains("another namespace"))
    }));
}

#[tokio::test]
async fn the_values_digest_depends_on_the_values_and_on_the_session() {
    async fn digest(scope: &Arc<SessionScope>, value: Value) -> String {
        let config = config(&value);
        Arc::clone(scope)
            .run(async { digest::of_values(&target(), &config).unwrap() })
            .await
    }
    let lab = Lab::empty();
    // Both live until the end, so they cannot have the same address.
    let (first, second) = (lab.access.scope(), lab.access.scope());
    let one = digest(&first, json!({ "a": 1, "b": 2 })).await;
    assert_eq!(one, digest(&first, json!({ "b": 2, "a": 1 })).await);
    assert_ne!(one, digest(&first, json!({ "a": 1, "b": 3 })).await);
    assert_ne!(one, digest(&second, json!({ "a": 1, "b": 2 })).await);
}
