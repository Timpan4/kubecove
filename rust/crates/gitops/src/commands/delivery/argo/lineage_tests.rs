//! Parents and source roles of an Application, against a fixture API server.
use super::super::ControllerQuery;
use super::*;
use crate::models::{
    DeliveryController, DeliveryLineage, DeliveryOverwriteEffect, DeliveryParent,
    DeliveryParentRelation, DeliveryRevisionRole,
};
use kubecove_kube::commands::discovery_fixture::{self, FixtureKind};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const APPS: &str = "/apis/argoproj.io/v1alpha1/applications";
const SET: &str = "/apis/argoproj.io/v1alpha1/namespaces/argocd/applicationsets/tenants";
const TRACKING: &str = "argocd.argoproj.io/tracking-id";

/// A synced Application `name` that reports the Applications and `ApplicationSets` in `children`.
fn app(name: &str, spec: Value, children: &[(&str, &str)]) -> Value {
    let resources: Vec<_> = children
        .iter()
        .map(|(kind, child)| {
            json!({ "group": "argoproj.io", "version": "v1alpha1", "kind": kind,
                    "namespace": "argocd", "name": child, "status": "Synced" })
        })
        .collect();
    let mut app = json!({
        "apiVersion": "argoproj.io/v1alpha1", "kind": "Application",
        "metadata": { "name": name, "namespace": "argocd", "uid": format!("{name}-uid") },
        "spec": {
            "source": { "repoURL": format!("https://git.example/{name}.git"), "path": "." },
            "destination": { "server": "https://kubernetes.default.svc", "namespace": name },
        },
        "status": { "sync": { "status": "Synced", "revision": "aaa" }, "resources": resources },
    });
    for (key, value) in spec.as_object().unwrap() {
        app["spec"][key] = value.clone();
    }
    app
}

fn track(mut object: Value, parent: &str) -> Value {
    let id = format!(
        "{parent}:argoproj.io/{}:argocd/{}",
        object["kind"].as_str().unwrap(),
        object["metadata"]["name"].as_str().unwrap()
    );
    object["metadata"]["annotations"] = json!({ TRACKING: id });
    object
}

fn tenant(name: &str) -> Value {
    let mut app = app(name, json!({}), &[]);
    app["metadata"]["ownerReferences"] = json!([{
        "apiVersion": "argoproj.io/v1alpha1", "kind": "ApplicationSet",
        "name": "tenants", "uid": "set-uid", "controller": true,
    }]);
    app
}

fn application_set(spec: Value) -> Value {
    json!({
        "apiVersion": "argoproj.io/v1alpha1", "kind": "ApplicationSet",
        "metadata": { "name": "tenants", "namespace": "argocd", "uid": "set-uid" },
        "spec": spec,
    })
}

fn denied() -> Value {
    json!({
        "kind": "Status", "apiVersion": "v1", "metadata": {}, "status": "Failure",
        "message": "forbidden", "reason": "Forbidden", "code": 403,
    })
}

/// Traces Application `name` in a cluster that serves `apps` and `set`.
async fn traced(name: &str, apps: &[Value], set: Option<Value>) -> DeliveryController {
    let kind = |kind, plural| FixtureKind {
        group: "argoproj.io",
        version: "v1alpha1",
        kind,
        plural,
        namespaced: true,
    };
    let mut answers = BTreeMap::from([(
        APPS.to_string(),
        json!({ "apiVersion": "argoproj.io/v1alpha1", "kind": "ApplicationList",
                "metadata": {}, "items": apps }),
    )]);
    for app in apps {
        let name = app["metadata"]["name"].as_str().unwrap();
        answers.insert(
            format!("/apis/argoproj.io/v1alpha1/namespaces/argocd/applications/{name}"),
            app.clone(),
        );
    }
    answers.extend(set.map(|set| (SET.to_string(), set)));
    let client = discovery_fixture::client_with_lists(
        &[
            kind("Application", "applications"),
            kind("ApplicationSet", "applicationsets"),
        ],
        answers,
    );
    read(&ControllerQuery {
        client: &client,
        cluster: "prod",
        kind: "Application",
        name,
        namespace: Some("argocd"),
        uid: None,
        managed: None,
    })
    .await
    .unwrap()
    .ok()
    .unwrap()
    .controller
}

fn lineage(controller: &DeliveryController) -> &DeliveryLineage {
    controller.lineage.as_ref().unwrap()
}

fn only_parent(controller: &DeliveryController) -> &DeliveryParent {
    let [parent] = lineage(controller).parents.as_slice() else {
        panic!("one parent, got {:?}", lineage(controller).parents);
    };
    parent
}

/// `child < parent` for each parent.
fn edges(controller: &DeliveryController) -> Vec<String> {
    lineage(controller)
        .parents
        .iter()
        .map(|parent| format!("{} < {}", parent.child.name, parent.object.name))
        .collect()
}

#[tokio::test]
async fn two_tenants_lead_to_one_application_set_and_their_own_repositories() {
    let set = application_set(json!({ "generators": [
        { "matrix": { "generators": [{ "git": {} }, { "clusters": {}, "selector": {} }] } },
        { "list": { "elements": [{ "tenant": "tenant-a", "token": "hunter2" }] } },
    ] }));
    let apps = [tenant("tenant-a"), tenant("tenant-b")];
    for name in ["tenant-a", "tenant-b"] {
        let controller = traced(name, &apps, Some(set.clone())).await;
        assert_eq!(
            controller.sources[0].label,
            format!("https://git.example/{name}.git")
        );
        assert_eq!(controller.destination.namespace.as_deref(), Some(name));

        let [claim] = controller.managed_by.as_slice() else {
            panic!("one claim, got {:?}", controller.managed_by);
        };
        assert_eq!(
            (claim.kind.as_str(), claim.name.as_str()),
            ("ApplicationSet", "tenants")
        );
        assert_eq!(claim.evidence.field, "metadata.ownerReferences[0]");
        assert_eq!(claim.evidence.object.name, name);
        assert_eq!(claim.confirmation, DeliveryClaimConfirmation::Confirmed);

        let parent = only_parent(&controller);
        assert_eq!(parent.relation, DeliveryParentRelation::GeneratedBy);
        assert_eq!(parent.object.uid.as_deref(), Some("set-uid"));
        assert_eq!(parent.child.name, name);
        let fields: Vec<_> = parent
            .generators
            .iter()
            .map(|generator| generator.evidence.field.as_str())
            .collect();
        assert_eq!(
            fields,
            [
                "spec.generators[0].matrix",
                "spec.generators[0].matrix.generators[0].git",
                "spec.generators[0].matrix.generators[1].clusters",
                "spec.generators[1].list",
            ]
        );
        // Which generator and element produced it is unknown, and no parameter is shown.
        assert!(
            controller
                .gaps
                .iter()
                .any(|gap| gap.message.contains("does not record which one produced"))
        );
        assert!(
            !serde_json::to_string(&controller)
                .unwrap()
                .contains("hunter2")
        );
    }
}

#[tokio::test]
async fn an_application_set_that_was_recreated_denied_or_deleted_is_not_confirmed() {
    let mut recreated = application_set(json!({}));
    recreated["metadata"]["uid"] = json!("new-uid");
    for (set, reason) in [
        (Some(recreated), DeliveryGapReason::Missing),
        (Some(denied()), DeliveryGapReason::Denied),
        (None, DeliveryGapReason::Missing),
    ] {
        let controller = traced("tenant-a", &[tenant("tenant-a")], set).await;
        let parent = only_parent(&controller);
        assert_eq!(parent.confirmation, DeliveryClaimConfirmation::Unknown);
        assert_eq!(
            controller.managed_by[0].confirmation,
            DeliveryClaimConfirmation::Unknown
        );
        // The reference keeps the UID that the Application names, not the live one.
        assert_eq!(parent.object.uid.as_deref(), Some("set-uid"));
        assert_eq!(parent.overwrite.effect, DeliveryOverwriteEffect::Unknown);
        assert!(
            controller.gaps.iter().any(|gap| gap.reason == reason
                && gap
                    .object
                    .as_ref()
                    .is_some_and(|object| object.kind == "ApplicationSet")),
            "{reason:?} {:?}",
            controller.gaps
        );
    }
}

#[tokio::test]
async fn an_application_set_resets_edits_unless_its_policy_leaves_out_updates() {
    let overwrite = async |spec: Value| {
        let controller = traced(
            "tenant-a",
            &[tenant("tenant-a")],
            Some(application_set(spec)),
        )
        .await;
        only_parent(&controller).overwrite.clone()
    };
    for (policy, effect) in [
        (json!({}), DeliveryOverwriteEffect::Resets),
        (
            json!({ "applicationsSync": "sync" }),
            DeliveryOverwriteEffect::Resets,
        ),
        (
            json!({ "applicationsSync": "create-update" }),
            DeliveryOverwriteEffect::Resets,
        ),
        (
            json!({ "applicationsSync": "create-only" }),
            DeliveryOverwriteEffect::Keeps,
        ),
        (
            json!({ "applicationsSync": "create-delete" }),
            DeliveryOverwriteEffect::Keeps,
        ),
        // Only about what happens to resources when the Application is deleted.
        (
            json!({ "preserveResourcesOnDeletion": true }),
            DeliveryOverwriteEffect::Resets,
        ),
    ] {
        let found = overwrite(json!({ "syncPolicy": policy })).await;
        assert_eq!(found.effect, effect, "{policy}");
        assert_eq!(found.exceptions, Vec::<String>::new());
    }

    let found = overwrite(json!({
        "ignoreApplicationDifferences": [
            { "name": "tenant-b", "jsonPointers": ["/spec/project"] },
            { "name": "tenant-a", "jsonPointers": ["/spec/syncPolicy"] },
            { "jqPathExpressions": [".spec.sources[].targetRevision"] },
        ],
        "preservedFields": { "annotations": ["note"] },
    }))
    .await;
    assert_eq!(found.effect, DeliveryOverwriteEffect::Resets);
    assert_eq!(
        found.exceptions,
        [
            "/spec/syncPolicy",
            ".spec.sources[].targetRevision",
            "metadata.annotations[\"note\"]"
        ]
    );
    assert!(found.message.contains("anything else in that list"));
}

#[tokio::test]
async fn follows_app_of_apps_above_an_application_set_and_reports_a_loop() {
    let heal = json!({ "syncPolicy": { "automated": { "selfHeal": true } } });
    // tenant-a < tenants < platform < root < platform
    let apps = [
        tenant("tenant-a"),
        track(
            app(
                "platform",
                heal,
                &[("ApplicationSet", "tenants"), ("Application", "root")],
            ),
            "root",
        ),
        track(
            app("root", json!({}), &[("Application", "platform")]),
            "platform",
        ),
    ];
    let set = track(application_set(json!({})), "platform");
    let controller = traced("tenant-a", &apps, Some(set)).await;
    assert_eq!(
        edges(&controller),
        [
            "tenant-a < tenants",
            "tenants < platform",
            "platform < root",
            "root < platform"
        ]
    );
    let parents = &lineage(&controller).parents;
    assert!(
        parents
            .iter()
            .all(|parent| parent.confirmation == DeliveryClaimConfirmation::Confirmed)
    );
    assert_eq!(parents[1].relation, DeliveryParentRelation::ManagedBy);
    assert_eq!(parents[1].evidence[1].field, "status.resources[0]");
    assert_eq!(parents[1].overwrite.effect, DeliveryOverwriteEffect::Resets);
    // Without automated sync a person has to start what resets the edit.
    assert_eq!(
        parents[2].overwrite.effect,
        DeliveryOverwriteEffect::ResetsOnSync
    );
    let loops: Vec<_> = controller
        .gaps
        .iter()
        .filter(|gap| gap.message.contains("lead back to"))
        .collect();
    assert_eq!(loops.len(), 1, "{:?}", controller.gaps);
}

#[tokio::test]
async fn stops_at_the_depth_bound_and_says_so() {
    let apps: Vec<_> = (0..9)
        .map(|level| {
            let child = format!("level-{}", level - 1);
            track(
                app(
                    &format!("level-{level}"),
                    json!({}),
                    &[("Application", &child)],
                ),
                &format!("level-{}", level + 1),
            )
        })
        .collect();
    let controller = traced("level-0", &apps, None).await;
    assert_eq!(edges(&controller).len(), 5);
    assert!(
        controller
            .gaps
            .iter()
            .any(|gap| gap.reason == DeliveryGapReason::Truncated)
    );
}

#[tokio::test]
async fn a_claimed_parent_that_does_not_define_the_child_resets_nothing() {
    let heal = || json!({ "syncPolicy": { "automated": { "selfHeal": true } } });
    let mut remote = heal();
    remote["destination"] = json!({ "server": "https://other.example" });
    let mut pruned = app("root", heal(), &[("Application", "shop")]);
    pruned["status"]["resources"][0]["requiresPruning"] = json!(true);
    for (root, confirmation) in [
        (
            app("root", heal(), &[]),
            DeliveryClaimConfirmation::NotReported,
        ),
        (
            app("root", remote, &[("Application", "shop")]),
            DeliveryClaimConfirmation::Unknown,
        ),
        (pruned, DeliveryClaimConfirmation::Confirmed),
    ] {
        let shop = track(app("shop", json!({}), &[]), "root");
        let controller = traced("shop", &[shop, root], None).await;
        let parent = only_parent(&controller);
        assert_eq!(parent.confirmation, confirmation);
        assert_eq!(controller.managed_by[0].confirmation, confirmation);
        assert_eq!(parent.overwrite.effect, DeliveryOverwriteEffect::Unknown);
    }
}

#[tokio::test]
async fn an_ignored_field_survives_a_sync_only_when_the_parent_respects_it() {
    let ignored = json!([
        { "group": "apps", "kind": "*", "jsonPointers": ["/spec/replicas"] },
        { "group": "argoproj.io", "kind": "Application", "jsonPointers": ["/spec/syncPolicy"] },
    ]);
    for (heals, respects, effect, exceptions) in [
        (true, false, DeliveryOverwriteEffect::Resets, 1),
        (true, true, DeliveryOverwriteEffect::Resets, 1),
        (false, false, DeliveryOverwriteEffect::ResetsOnSync, 0),
        (false, true, DeliveryOverwriteEffect::ResetsOnSync, 1),
    ] {
        let options = if respects {
            json!(["RespectIgnoreDifferences=true"])
        } else {
            json!([])
        };
        let root = app(
            "root",
            json!({
                "ignoreDifferences": ignored,
                "syncPolicy": { "automated": { "selfHeal": heals }, "syncOptions": options },
            }),
            &[("Application", "shop")],
        );
        let shop = track(app("shop", json!({}), &[]), "root");
        let controller = traced("shop", &[shop, root], None).await;
        let overwrite = &only_parent(&controller).overwrite;
        assert_eq!(overwrite.effect, effect);
        assert_eq!(overwrite.exceptions.len(), exceptions, "{heals} {respects}");
        assert_eq!(
            overwrite.message.contains("the next sync resets it"),
            heals && !respects
        );
    }
}

#[tokio::test]
async fn a_selective_sync_does_not_promise_to_reset_an_ignored_edit() {
    for heals in [true, false] {
        for (selective, kind) in [
            (true, "Application"),
            (false, "Application"),
            (true, "Other"),
        ] {
            let options = if selective {
                json!(["ApplyOutOfSyncOnly=true"])
            } else {
                json!([])
            };
            let root = app(
                "root",
                json!({
                    "ignoreDifferences": [
                        { "group": "argoproj.io", "kind": kind, "jsonPointers": ["/spec/x"] },
                    ],
                    "syncPolicy": { "automated": { "selfHeal": heals }, "syncOptions": options },
                }),
                &[("Application", "shop")],
            );
            let shop = track(app("shop", json!({}), &[]), "root");
            let controller = traced("shop", &[shop, root], None).await;
            let overwrite = &only_parent(&controller).overwrite;
            let qualified = selective && kind == "Application";
            assert_eq!(
                overwrite.message.contains("is not reset while"),
                qualified,
                "{}",
                overwrite.message
            );
            assert!(!qualified || !overwrite.message.contains("the next sync resets it"));
            assert_eq!(
                overwrite
                    .evidence
                    .iter()
                    .any(|fact| fact.field == "spec.syncPolicy.syncOptions"),
                qualified
            );
        }
    }
}

#[tokio::test]
async fn values_from_a_second_repository_keep_both_revisions_and_roles() {
    let mut shop = app(
        "shop",
        json!({ "source": null, "sources": [
            { "repoURL": "https://charts.example", "chart": "redis", "targetRevision": "7.*",
              "helm": {
                  "valueFiles": ["values.yaml", "$values/redis/prod.yaml", "$missing/x.yaml?token=hunter2"],
                  "fileParameters": [{ "name": "acl", "path": "$values/acl.conf" }],
              } },
            { "repoURL": "https://git.example/values.git", "ref": "values" },
            { "repoURL": "https://git.example/extra.git", "path": "extra" },
        ] }),
        &[],
    );
    shop["status"]["sync"] = json!({ "status": "Synced", "revisions": ["7.4.0", "bbb", "ccc"] });
    shop["status"]["conditions"] = json!([
        { "type": "RepeatedResourceWarning",
          "message": "Resource /ConfigMap/shop/redis appeared 2 times among application resources." },
        { "type": "OrphanedResourceWarning", "message": "Application has 1 orphaned resources" },
    ]);
    let controller = traced("shop", &[shop], None).await;

    let roles = &lineage(&controller).source_roles;
    let renders: Vec<_> = roles.iter().map(|role| role.renders).collect();
    assert_eq!(renders, [true, false, true]);
    assert_eq!(roles[1].reference.as_deref(), Some("values"));
    let files: Vec<_> = roles[0]
        .values_from
        .iter()
        .map(|file| {
            (
                file.file.as_str(),
                file.source_index,
                file.evidence.field.as_str(),
            )
        })
        .collect();
    assert_eq!(
        files,
        [
            (
                "$values/redis/prod.yaml",
                Some(1),
                "spec.sources[0].helm.valueFiles[1]"
            ),
            (
                "$missing/x.yaml",
                None,
                "spec.sources[0].helm.valueFiles[2]"
            ),
            (
                "$values/acl.conf",
                Some(1),
                "spec.sources[0].helm.fileParameters[0].path"
            ),
        ]
    );
    let available: Vec<_> = controller
        .revisions
        .iter()
        .filter(|revision| revision.role == DeliveryRevisionRole::Available)
        .map(|revision| (revision.source_index, revision.value.as_str()))
        .collect();
    assert_eq!(
        available,
        [(Some(0), "7.4.0"), (Some(1), "bbb"), (Some(2), "ccc")]
    );

    let warnings: Vec<_> = controller
        .statuses
        .iter()
        .filter(|status| status.label == "Condition")
        .map(|status| (status.value.as_str(), status.evidence.field.as_str()))
        .collect();
    assert_eq!(
        warnings,
        [("RepeatedResourceWarning", "status.conditions[0]")]
    );
    // The warning names the object. Which sources render it stays unknown.
    assert!(
        controller
            .gaps
            .iter()
            .any(|gap| gap.message.contains("does not report which sources"))
    );
}

#[tokio::test]
async fn two_claims_that_lead_to_one_parent_are_both_confirmed() {
    let mut root = app("root", json!({}), &[("Application", "shop")]);
    root["metadata"]["namespace"] = json!("argocd");
    // The tracking ID names the parent with its namespace, the label without it.
    let mut shop = track(app("shop", json!({}), &[]), "argocd_root");
    shop["metadata"]["labels"] = json!({ "argocd.argoproj.io/application": "root" });
    let controller = traced("shop", &[shop, root], None).await;
    assert_eq!(controller.managed_by.len(), 2);
    let parent = only_parent(&controller);
    for claim in &controller.managed_by {
        assert_eq!(claim.confirmation, DeliveryClaimConfirmation::Confirmed);
        assert!(parent.evidence.contains(&claim.evidence));
    }
    assert_eq!(parent.evidence.len(), 3);
}
