//! What each transport submits for an Application outside Argo CD's own namespace.
use super::fake_argo::{Fixture, request};
use super::payload::kubernetes_sync_payload;
use super::resolve::{recorded_retry, resolve_sync};
use super::*;
use crate::models::ArgoManagedResource;

const SHA: &str = "9b7e4d2c81f05a3e6d9c2b1a0f8e7d6c5b4a3921";
const SYNC_TARGET: &str =
    "POST /api/v1/applications/shop/sync?appNamespace=team-apps&project=storefront";

fn source() -> Value {
    json!({ "repoURL": "https://git.example/shop", "path": "deploy", "targetRevision": "main" })
}

fn chart_source() -> Value {
    json!({ "repoURL": "https://charts.example", "chart": "shop", "targetRevision": "1.2.0" })
}

fn application(spec: Value, sync: Value) -> Value {
    let mut application = json!({
        "metadata": {
            "name": "shop",
            "namespace": "team-apps",
            "uid": "uid-shop",
            "resourceVersion": "42"
        },
        "spec": {
            "project": "storefront",
            "syncPolicy": { "syncOptions": ["ServerSideApply=true", "Prune=false"] }
        },
        "status": {
            "operationState": {
                "phase": "Failed",
                "startedAt": "2026-12-23T08:00:00Z",
                "operation": { "sync": sync }
            }
        }
    });
    for (name, value) in spec.as_object().expect("spec fields") {
        application["spec"][name] = value.clone();
    }
    application
}

fn sync(replace: bool) -> ArgoOperationRequest {
    ArgoOperationRequest {
        prune: Some(true),
        dry_run: Some(false),
        replace: Some(replace),
        ..request("sync", "team-apps")
    }
}

/// Reviews and confirms `request`, and returns the review with the one write it caused.
async fn submitted(
    application: Value,
    request: ArgoOperationRequest,
) -> (ArgoOperationPreflight, (String, Value)) {
    let fixture = Fixture::new(application).await;
    let review = fixture.review(request).await.unwrap();
    assert!(fixture.execute(&review).await.unwrap().accepted);
    let writes = fixture.argo.writes();
    assert_eq!(writes.len(), 1);
    (review, writes[0].clone())
}

async fn refused(application: Value, request: ArgoOperationRequest) -> String {
    let fixture = Fixture::new(application).await;
    let error = fixture.review(request).await.unwrap_err();
    assert_eq!(error.kind, AppErrorKind::ArgoOperationUnavailable);
    assert!(
        fixture.argo.writes().is_empty(),
        "{:?}",
        fixture.argo.writes()
    );
    error.message
}

#[tokio::test]
async fn sync_names_its_application_in_the_body_and_keeps_the_applications_options() {
    let (review, write) = submitted(
        application(json!({ "source": source() }), Value::Null),
        sync(false),
    )
    .await;
    assert_eq!(
        write,
        (
            SYNC_TARGET.to_owned(),
            json!({
                "appNamespace": "team-apps",
                "project": "storefront",
                "revision": null,
                "resources": [],
                "prune": true,
                "dryRun": false
            })
        )
    );
    assert_eq!(
        review.sync_options.expect("effective options"),
        ["ServerSideApply=true", "Prune=false"]
    );
}

#[tokio::test]
async fn a_chosen_option_is_added_to_the_applications_options() {
    let (review, (_, body)) = submitted(
        application(json!({ "source": source() }), Value::Null),
        sync(true),
    )
    .await;
    let effective = ["ServerSideApply=true", "Prune=false", "Replace=true"];
    assert_eq!(body["syncOptions"], json!({ "items": effective }));
    assert_eq!(review.sync_options.expect("effective options"), effective);
}

#[tokio::test]
async fn retry_replays_a_sync_that_the_server_recorded_with_its_source() {
    let (review, write) = submitted(
        application(
            json!({ "source": source() }),
            json!({
                "source": source(),
                "revision": SHA,
                "prune": true,
                "syncOptions": ["ServerSideApply=true"]
            }),
        ),
        request("retry", "team-apps"),
    )
    .await;
    assert_eq!(
        write,
        (
            SYNC_TARGET.to_owned(),
            json!({
                "appNamespace": "team-apps",
                "project": "storefront",
                "revision": SHA,
                "resources": [],
                "prune": true,
                "syncOptions": { "items": ["ServerSideApply=true"] }
            })
        )
    );
    assert_eq!(
        review.sync_options.expect("effective options"),
        ["ServerSideApply=true"]
    );
}

#[tokio::test]
async fn retry_sends_multi_source_revisions_with_their_positions() {
    let sources = json!([source(), chart_source()]);
    let (_, write) = submitted(
        application(
            json!({ "sources": sources }),
            // A rollback records an empty source beside its sources.
            json!({ "source": { "repoURL": "" }, "sources": sources, "revisions": [SHA, "1.2.0"] }),
        ),
        request("retry", "team-apps"),
    )
    .await;
    assert_eq!(
        write,
        (
            SYNC_TARGET.to_owned(),
            json!({
                "appNamespace": "team-apps",
                "project": "storefront",
                "revisions": [SHA, "1.2.0"],
                "sourcePositions": [1, 2],
                "resources": [],
                "syncOptions": { "items": [] }
            })
        )
    );
}

#[tokio::test]
async fn retry_refuses_other_sources_and_fields_it_cannot_replay() {
    const CHANGED: &str =
        "the Application's source changed since the recorded sync; review a new sync instead";
    let mut moved = source();
    moved["path"] = json!("deploy/next");
    let single = json!({ "source": source() });
    let multiple = json!({ "sources": [source(), chart_source()] });
    for (spec, recorded, message) in [
        (&single, json!({ "source": moved }), CHANGED),
        (&single, json!({ "sources": [source()] }), CHANGED),
        (&multiple, json!({ "source": source() }), CHANGED),
        (
            &multiple,
            json!({ "sources": [chart_source(), source()] }),
            CHANGED,
        ),
        (
            &multiple,
            json!({ "sources": [source(), chart_source()], "revisions": [SHA] }),
            "recorded sync revisions do not match the Application's sources",
        ),
        (
            &single,
            json!({ "source": "https://git.example/shop" }),
            "recorded sync source is invalid",
        ),
    ] {
        assert_eq!(
            refused(
                application(spec.clone(), recorded),
                request("retry", "team-apps")
            )
            .await,
            message
        );
    }
    let unsupported = refused(
        application(single, json!({ "source": source(), "manifests": ["a"] })),
        request("retry", "team-apps"),
    )
    .await;
    assert!(unsupported.contains("unsupported fields"), "{unsupported}");
}

#[test]
fn recorded_sources_ignore_empty_fields_but_not_written_values() {
    let retry = |current: Value, recorded: Value| {
        recorded_retry(
            &request("retry", "team-apps"),
            &application(json!({ "source": current }), Value::Null),
            &json!({ "source": recorded }),
        )
    };
    let written = json!({
        "repoURL": "https://git.example/shop",
        "path": "deploy",
        "targetRevision": "main",
        "chart": "",
        "directory": { "recurse": false }
    });
    assert!(retry(written, source()).is_ok());

    let mut values = source();
    values["helm"] = json!({ "valuesObject": { "ingress": { "enabled": false } } });
    assert!(retry(values.clone(), values.clone()).is_ok());
    assert!(retry(values, source()).is_err());
}

#[test]
fn retry_compares_a_hydrated_application_with_its_sync_source() {
    let hydrated = application(
        json!({ "sourceHydrator": {
            "drySource": { "repoURL": "https://git.example/shop", "path": "dry", "targetRevision": "main" },
            "syncSource": { "targetBranch": "env/prod", "path": "rendered" }
        }}),
        Value::Null,
    );
    let recorded = json!({ "source": {
        "repoURL": "https://git.example/shop",
        "path": "rendered",
        "targetRevision": "env/prod"
    }});
    assert!(recorded_retry(&request("retry", "team-apps"), &hydrated, &recorded).is_ok());
}

#[test]
fn automated_sync_keeps_the_server_on_the_followed_revision() {
    let retry = |transport: &str, automated: Value, recorded: Value| {
        recorded_retry(
            &ArgoOperationRequest {
                transport: transport.into(),
                ..request("retry", "team-apps")
            },
            &application(
                json!({ "source": source(), "syncPolicy": { "automated": automated } }),
                Value::Null,
            ),
            &recorded,
        )
    };
    let commit = json!({ "source": source(), "revision": SHA });
    let error = retry("connected", json!({}), commit.clone()).unwrap_err();
    assert!(
        error.message.contains("automated sync"),
        "{}",
        error.message
    );
    // The controller takes any revision, and the server does when nothing is overridden.
    assert!(retry("kubernetes", json!({}), commit.clone()).is_ok());
    assert!(retry("connected", json!({ "enabled": false }), commit).is_ok());
    let followed = json!({ "source": source(), "revision": "main" });
    assert!(retry("connected", json!({}), followed).is_ok());
    let dry_run = json!({ "source": source(), "revision": SHA, "dryRun": true });
    assert!(retry("connected", json!({}), dry_run).is_ok());
}

#[tokio::test]
async fn a_single_revision_is_refused_for_several_sources() {
    const IGNORED: &str =
        "Argo CD ignores a single revision for an Application with several sources";
    let spec = json!({ "sources": [source(), chart_source()] });
    let mut override_revision = sync(false);
    override_revision.revision = Some("release-2".into());
    assert_eq!(
        refused(
            application(spec.clone(), Value::Null),
            override_revision.clone()
        )
        .await,
        IGNORED
    );
    // One entry in `sources` still makes it a multi-source Application.
    let one = json!({ "sources": [source()] });
    assert_eq!(
        refused(application(one, Value::Null), override_revision).await,
        IGNORED
    );
    submitted(application(spec, Value::Null), sync(false)).await;
}

#[tokio::test]
async fn terminate_and_resource_actions_name_the_application_too() {
    let mut running = application(json!({ "source": source() }), json!({}));
    running["status"]["operationState"]["phase"] = json!("Running");
    let (_, (target, _)) = submitted(running, request("terminate", "team-apps")).await;
    assert_eq!(
        target,
        "DELETE /api/v1/applications/shop/operation?appNamespace=team-apps&project=storefront"
    );

    let fixture = Fixture::new(application(json!({ "source": source() }), Value::Null)).await;
    fixture.argo.set_actions(json!([{ "name": "restart" }]));
    let review = fixture
        .review(ArgoOperationRequest {
            resource_action: Some("restart".into()),
            resources: vec![ArgoManagedResource {
                group: Some("apps".into()),
                version: Some("v1".into()),
                kind: Some("Deployment".into()),
                namespace: Some("shop".into()),
                name: Some("web".into()),
                ..Default::default()
            }],
            ..request("resourceAction", "team-apps")
        })
        .await
        .unwrap();
    fixture.execute(&review).await.unwrap();
    assert_eq!(
        fixture.argo.writes(),
        [(
            "POST /api/v1/applications/shop/resource/actions/v2?appNamespace=team-apps&project=storefront"
                .to_owned(),
            json!({
                "appNamespace": "team-apps",
                "project": "storefront",
                "group": "apps",
                "version": "v1",
                "kind": "Deployment",
                "namespace": "shop",
                "resourceName": "web",
                "action": "restart",
                "resourceActionParameters": []
            })
        )]
    );
}

#[test]
fn a_kubernetes_sync_carries_the_applications_options_and_no_api_fields() {
    let mut sync = ArgoOperationRequest {
        transport: "kubernetes".into(),
        ..sync(false)
    };
    let live = application(json!({ "source": source() }), Value::Null);
    let options = resolve_sync(&mut sync, &live).unwrap();
    assert_eq!(options, ["ServerSideApply=true", "Prune=false"]);
    assert_eq!(
        kubernetes_sync_payload(&sync).unwrap(),
        json!({
            "revision": null,
            "resources": [],
            "prune": true,
            "dryRun": false,
            "syncOptions": ["ServerSideApply=true", "Prune=false"]
        })
    );

    let sources = json!([source(), chart_source()]);
    let retry = recorded_retry(
        &ArgoOperationRequest {
            transport: "kubernetes".into(),
            ..request("retry", "team-apps")
        },
        &application(json!({ "sources": sources }), Value::Null),
        &json!({ "sources": sources, "revisions": [SHA, "1.2.0"] }),
    )
    .unwrap();
    assert_eq!(
        kubernetes_sync_payload(&retry).unwrap(),
        json!({ "revisions": [SHA, "1.2.0"], "resources": [], "syncOptions": [] })
    );
}
