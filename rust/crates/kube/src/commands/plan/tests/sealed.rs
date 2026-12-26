//! Secret writes and deletions: a value reaches the API server and nothing else.

use super::*;
use k8s_openapi::{ByteString, api::core::v1::Secret};
use std::sync::atomic::{AtomicUsize, Ordering};

const VALUE: &str = "hunter2";
const ENCODED: &str = "aHVudGVyMg==";

fn secret(name: &str) -> Value {
    let mut secret = object("Secret", Some("shop"), name);
    secret["data"] = json!({"old": ENCODED});
    secret
}

fn shape() -> Value {
    json!({"metadata": {"name": "repo", "namespace": "shop"}, "stringData": {"url": "https://git"}})
}

/// Copies the password of the Secret `source`, if that is still the reviewed one.
fn copy_from(source: &Value, key: &'static str, calls: &Arc<AtomicUsize>) -> SealedBuild {
    let name = source["metadata"]["name"].as_str().unwrap().to_owned();
    let version = source["metadata"]["resourceVersion"].clone();
    let calls = Arc::clone(calls);
    Box::new(move |client| {
        let (name, version) = (name.clone(), version.clone());
        calls.fetch_add(1, Ordering::SeqCst);
        async move {
            let source = kube::Api::<Secret>::namespaced(client, "shop")
                .get(&name)
                .await?;
            if json!(source.metadata.resource_version) != version {
                return Err(AppError::new(
                    "The credential changed since the review.",
                    AppErrorKind::Validation,
                ));
            }
            let value = ByteString(VALUE.into());
            Ok(SealedValues::new(BTreeMap::from([(key.to_owned(), value)])))
        }
        .boxed()
    })
}

struct Case {
    lab: Lab,
    source: Value,
    target: Value,
    preview: PlanPreview,
    calls: Arc<AtomicUsize>,
}

/// Reviews a Secret that gets its password from another one.
async fn review(exists: bool, key: &'static str) -> Case {
    let (source, target) = (secret("source"), secret("repo"));
    let lab = Lab::new(&[source.clone(), object("Namespace", None, "shop")]);
    if exists {
        let path = path_of(&target);
        lab.api().objects.insert(path, target.clone());
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let live = exists.then(|| lab.live(&target));
    let mut reviewer =
        Box::pin(lab.begin(PlanKind::GitOpsAdministration, PlanFailurePolicy::Stop)).await;
    Box::pin(reviewer.sealed(
        &resource(&target),
        live.as_ref(),
        shape(),
        copy_from(&source, key, &calls),
        meta(PlanOperation::Edit),
    ))
    .await
    .unwrap();
    let preview = lab.complete(reviewer);
    Case {
        lab,
        source,
        target,
        preview,
        calls,
    }
}

fn assert_hidden(value: &impl serde::Serialize) {
    let text = serde_json::to_string(value).unwrap();
    assert!(!text.contains(VALUE) && !text.contains(ENCODED), "{text}");
}

#[tokio::test(start_paused = true)]
async fn the_credential_is_read_in_the_confirmed_write_and_never_shown() {
    for exists in [false, true] {
        let case = Box::pin(review(exists, "password")).await;
        let item = &case.preview.items[0];
        assert_eq!(item.review, PlanItemReviewState::Ready);
        assert_eq!((&item.before_yaml, &item.after_yaml), (&None, &None));
        assert_eq!(
            item.partial_reason.as_deref(),
            Some("Secret values are not shown.")
        );
        assert_hidden(&case.preview);
        assert_eq!(case.calls.load(Ordering::SeqCst), 0);

        let run = case.lab.run(&case.preview).await;
        assert_eq!(outcomes(&run), [Outcome::Applied]);
        assert_hidden(&run);
        assert_eq!(case.calls.load(Ordering::SeqCst), 1);
        let api = case.lab.api();
        assert_eq!(api.writes.len(), 1);
        let stored = &api.objects[&path_of(&case.target)];
        assert_eq!(stored["data"]["password"], ENCODED);
        assert_eq!(stored["stringData"]["url"], "https://git");
    }
}

#[tokio::test(start_paused = true)]
async fn a_changed_credential_or_target_means_no_write() {
    for change_source in [true, false] {
        let case = Box::pin(review(true, "password")).await;
        let changed = if change_source {
            &case.source
        } else {
            &case.target
        };
        case.lab.api().objects.get_mut(&path_of(changed)).unwrap()["metadata"]["resourceVersion"] =
            json!("other");
        let run = case.lab.run(&case.preview).await;
        assert_eq!(outcomes(&run), [Outcome::Failed]);
        assert_eq!(
            case.calls.load(Ordering::SeqCst),
            usize::from(change_source)
        );
        assert_eq!(case.lab.api().writes, [] as [std::string::String; 0]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_refusal_that_repeats_the_credential_is_not_passed_on() {
    let case = Box::pin(review(true, "password")).await;
    case.lab.reply(
        &format!("PATCH {}", path_of(&case.target)),
        Reply::Status(400, "admission webhook denied password hunter2"),
    );
    let run = case.lab.run(&case.preview).await;
    assert_eq!(outcomes(&run), [Outcome::Failed]);
    assert_eq!(
        message(&run, 0),
        "Kubernetes refused the Secret with status 400."
    );
}

#[tokio::test(start_paused = true)]
async fn a_credential_cannot_replace_a_reviewed_field() {
    let case = Box::pin(review(true, "url")).await;
    let run = case.lab.run(&case.preview).await;
    assert_eq!(outcomes(&run), [Outcome::Failed]);
    assert_hidden(&run);
    assert_eq!(case.lab.api().writes, [] as [std::string::String; 0]);
}

#[tokio::test(start_paused = true)]
async fn only_gitops_administration_writes_a_secret() {
    let (source, other) = (secret("source"), config("a"));
    let lab = Lab::new(&[source.clone(), other.clone()]);
    let calls = Arc::new(AtomicUsize::new(0));
    for (kind, target) in [
        (PlanKind::Manifests, &source),
        (PlanKind::GitOpsAdministration, &other),
    ] {
        let mut reviewer = Box::pin(lab.begin(kind, PlanFailurePolicy::Stop)).await;
        let live = lab.live(target);
        let refused = Box::pin(reviewer.sealed(
            &resource(target),
            Some(&live),
            shape(),
            copy_from(&source, "password", &calls),
            meta(PlanOperation::Edit),
        ))
        .await;
        assert!(refused.is_err());
    }

    // A plain patch refuses a Secret here too.
    let preview = lab
        .label(
            &[&source],
            PlanKind::GitOpsAdministration,
            PlanFailurePolicy::Stop,
        )
        .await;
    assert_eq!(reviews_of(&preview), [PlanItemReviewState::Blocked]);
}

#[test]
fn the_debug_form_holds_no_value() {
    let value = ByteString(VALUE.into());
    let values = SealedValues::new(BTreeMap::from([("password".to_owned(), value)]));
    assert_eq!(format!("{values:?}"), "SealedValues(hidden)");
}

const LABEL: &str = "argocd.argoproj.io/secret-type";

/// A Secret with the value in its data and in an annotation, which a metadata read returns too.
fn registered(secret_type: Option<&str>) -> Value {
    let mut secret = secret("repo");
    secret["metadata"]["annotations"] =
        json!({"kubectl.kubernetes.io/last-applied-configuration": VALUE, "copy": VALUE});
    if let Some(secret_type) = secret_type {
        secret["metadata"]["labels"] = json!({LABEL: secret_type});
    }
    secret
}

async fn review_deletion(lab: &Lab, kind: PlanKind, target: &Value) -> PlanPreview {
    let mut reviewer = Box::pin(lab.begin(kind, PlanFailurePolicy::Stop)).await;
    let live = lab.live(target);
    Box::pin(reviewer.delete(&resource(target), &live, None, meta(PlanOperation::Delete)))
        .await
        .unwrap();
    let preview = lab.complete(reviewer);
    assert_hidden(&preview);
    assert_eq!(preview.items[0].before_yaml, None);
    assert_eq!(preview.items[0].after_yaml, None);
    preview
}

#[tokio::test(start_paused = true)]
async fn a_registration_in_argo_cd_is_deleted_without_showing_it() {
    for secret_type in ["repository", "repo-creds", "cluster"] {
        let target = registered(Some(secret_type));
        let lab = Lab::new(std::slice::from_ref(&target));
        let preview = review_deletion(&lab, PlanKind::GitOpsAdministration, &target).await;
        assert_eq!(
            preview.items[0].partial_reason.as_deref(),
            Some("Secret values are not shown.")
        );
        let run = lab.run(&preview).await;
        assert_eq!(outcomes(&run), [Outcome::Applied], "{secret_type}");
        assert_hidden(&run);
        assert!(lab.api().objects.is_empty());
        assert_eq!(lab.api().writes, [format!("DELETE {}", path_of(&target))]);
    }
}

#[tokio::test(start_paused = true)]
async fn every_other_deletion_of_a_secret_is_refused() {
    for (kind, secret_type) in [
        (PlanKind::GitOpsAdministration, None),
        (PlanKind::GitOpsAdministration, Some("other")),
        (PlanKind::Manifests, Some("repository")),
        (PlanKind::BulkAction, Some("repository")),
    ] {
        let target = registered(secret_type);
        let lab = Lab::new(std::slice::from_ref(&target));
        let preview = review_deletion(&lab, kind, &target).await;
        assert_eq!(reviews_of(&preview), [PlanItemReviewState::Blocked]);
        assert_eq!(preview.review_id, None);
    }
}

#[tokio::test(start_paused = true)]
async fn a_registration_that_changed_after_the_review_is_not_deleted() {
    let changes: [(&str, Value); 4] = [
        ("labels", json!({})),
        ("labels", json!({LABEL: "cluster"})),
        ("uid", json!("other")),
        ("resourceVersion", json!("other")),
    ];
    for (field, value) in changes {
        let target = registered(Some("repository"));
        let lab = Lab::new(std::slice::from_ref(&target));
        let preview = review_deletion(&lab, PlanKind::GitOpsAdministration, &target).await;
        lab.api().objects.get_mut(&path_of(&target)).unwrap()["metadata"][field] = value;
        let run = lab.run(&preview).await;
        assert_eq!(outcomes(&run), [Outcome::Failed], "{field}");
        assert_hidden(&run);
        assert!(lab.api().writes.is_empty(), "{field}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_refused_deletion_does_not_repeat_the_value() {
    let target = registered(Some("repository"));
    let lab = Lab::new(std::slice::from_ref(&target));
    let preview = review_deletion(&lab, PlanKind::GitOpsAdministration, &target).await;
    lab.reply(
        &format!("DELETE {}", path_of(&target)),
        Reply::Status(403, "admission webhook denied hunter2"),
    );
    let run = lab.run(&preview).await;
    assert_eq!(outcomes(&run), [Outcome::Failed]);
    assert_hidden(&run);
}
