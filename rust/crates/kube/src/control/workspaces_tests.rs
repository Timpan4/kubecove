// Failure modes (ADR 0056): one person reads or changes another's workspace, a recreated user
// inherits the previous one's workspaces, a save silently drops another client's change or a
// newer client's fields, and one person fills the cluster's storage.
use super::super::tests::{client, status};
use super::*;
use http::Method;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

fn person(name: &str) -> UserRecord {
    serde_json::from_value(json!({
        "apiVersion": "kubecove.io/v1alpha1", "kind": "User",
        "metadata": { "name": format!("u-{name}"), "uid": format!("uid-{name}") },
        "spec": { "issuer": "i", "subject": name },
    }))
    .map_err(|error| AppError::new(error.to_string(), AppErrorKind::Internal))
    .and_then(|object| UserRecord::from_object(&object))
    .unwrap()
}

type Objects = Arc<Mutex<BTreeMap<String, Value>>>;

/// The parts of the API server that the client relies on.
fn cluster() -> (WorkspaceClient, Objects) {
    let objects = Objects::default();
    let stored = Arc::clone(&objects);
    let control = client(move |method, target, body| {
        let mut objects = stored.lock().unwrap();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let path = path
            .strip_prefix("/apis/kubecove.io/v1alpha1/namespaces/kubecove/workspaces")
            .expect("only this resource and namespace");
        let name = path.trim_start_matches('/').to_owned();
        let version = |object: &Value| object["metadata"]["resourceVersion"].clone();
        match *method {
            Method::GET if name.is_empty() => {
                let user = query
                    .split('&')
                    .find_map(|part| part.strip_prefix("labelSelector=kubecove.io%2Fuser%3D"))
                    .expect("a list names its user");
                let items = objects
                    .values()
                    .filter(|object| object["metadata"]["labels"][USER_LABEL] == user)
                    .collect::<Vec<_>>();
                let list = json!({
                    "kind": "WorkspaceList", "apiVersion": "kubecove.io/v1alpha1",
                    "metadata": { "resourceVersion": "1" }, "items": items,
                });
                (200, list.to_string())
            }
            Method::GET => match objects.get(&name) {
                Some(object) => (200, object.to_string()),
                None => status(404, "NotFound"),
            },
            Method::POST => {
                let name = body["metadata"]["name"].as_str().unwrap().to_owned();
                if objects.contains_key(&name) {
                    return status(409, "AlreadyExists");
                }
                let mut object = body.clone();
                object["metadata"]["resourceVersion"] = json!("1");
                object["metadata"]["uid"] = json!(format!("object-{name}"));
                objects.insert(name, object.clone());
                (201, object.to_string())
            }
            Method::PUT => {
                let Some(current) = objects.get_mut(&name) else {
                    return status(404, "NotFound");
                };
                if version(current) != version(body) {
                    return status(409, "Conflict");
                }
                let next = version(current).as_str().unwrap().parse::<u32>().unwrap() + 1;
                *current = body.clone();
                current["metadata"]["resourceVersion"] = json!(next.to_string());
                (200, current.to_string())
            }
            Method::DELETE => {
                assert_eq!(
                    body["preconditions"]["uid"],
                    objects[&name]["metadata"]["uid"]
                );
                objects.remove(&name);
                (
                    200,
                    json!({"kind": "Status", "status": "Success"}).to_string(),
                )
            }
            _ => panic!("unexpected {method}"),
        }
    });
    (control.workspaces(), objects)
}

fn document(id: &str, name: &str) -> Value {
    json!({ "id": id, "name": name, "scope": { "clusterContext": "prod" } })
}

fn change(base: Option<&Value>, document: Value) -> MyWorkspaceUpdate {
    MyWorkspaceUpdate {
        id: document["id"].as_str().unwrap().to_owned(),
        base: base.cloned(),
        document,
    }
}

fn with(document: &Value, key: &str, value: Value) -> Value {
    let mut next = document.clone();
    next[key] = value;
    next
}

#[tokio::test]
async fn a_person_reaches_only_their_own_workspaces() {
    let (workspaces, objects) = cluster();
    let (anna, bo) = (person("anna"), person("bo"));
    let original = document("w1", "Payments");
    workspaces
        .save(&anna, change(None, original.clone()))
        .await
        .unwrap();

    assert_eq!(workspaces.list(&bo).await.unwrap(), []);
    // The same ID is another object for another person.
    let update = change(
        Some(&original),
        with(&original, "name", json!("Taken over")),
    );
    assert_eq!(
        workspaces.save(&bo, update).await.unwrap(),
        MyWorkspaceSaved::Deleted
    );
    workspaces.delete(&bo, "w1").await.unwrap();
    // Someone with Kubernetes access relabels it, but its owner is still Anna.
    objects.lock().unwrap().values_mut().next().unwrap()["metadata"]["labels"][USER_LABEL] =
        json!("u-bo");
    assert_eq!(workspaces.list(&bo).await.unwrap(), []);
    objects.lock().unwrap().values_mut().next().unwrap()["metadata"]["labels"][USER_LABEL] =
        json!("u-anna");
    let kept = workspaces.list(&anna).await.unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].document, original);

    let object = objects.lock().unwrap().values().next().unwrap().clone();
    let owner = &object["metadata"]["ownerReferences"][0];
    assert_eq!(
        (&owner["kind"], &owner["uid"]),
        (&json!("User"), &json!("uid-anna"))
    );
}

#[tokio::test]
async fn a_recreated_user_does_not_inherit_workspaces() {
    let (workspaces, objects) = cluster();
    let before = person("anna");
    let original = document("w1", "Payments");
    workspaces
        .save(&before, change(None, original.clone()))
        .await
        .unwrap();
    let after = UserRecord {
        uid: "uid-new".into(),
        ..before
    };
    assert_eq!(workspaces.list(&after).await.unwrap(), []);
    assert!(
        workspaces
            .save(&after, change(None, original))
            .await
            .is_err()
    );
    assert!(workspaces.delete(&after, "w1").await.is_err());
    assert_eq!(objects.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn saves_from_two_clients_are_merged_or_refused() {
    let (workspaces, _) = cluster();
    let anna = person("anna");
    let original = with(&document("w1", "Payments"), "fromNewerClient", json!([1]));
    workspaces
        .save(&anna, change(None, original.clone()))
        .await
        .unwrap();
    // A retry after a lost answer changes nothing.
    assert_eq!(
        workspaces
            .save(&anna, change(None, original.clone()))
            .await
            .unwrap(),
        MyWorkspaceSaved::Saved {
            document: original.clone()
        }
    );
    let renamed = with(&original, "name", json!("Billing"));
    workspaces
        .save(&anna, change(Some(&original), renamed.clone()))
        .await
        .unwrap();

    let forwards = with(&original, "portForwards", json!([{ "id": "f" }]));
    let merged = with(&renamed, "portForwards", json!([{ "id": "f" }]));
    assert_eq!(
        workspaces
            .save(&anna, change(Some(&original), forwards))
            .await
            .unwrap(),
        MyWorkspaceSaved::Saved {
            document: merged.clone()
        }
    );
    let other = with(&original, "name", json!("Checkout"));
    assert_eq!(
        workspaces
            .save(&anna, change(Some(&original), other))
            .await
            .unwrap(),
        MyWorkspaceSaved::Conflict {
            document: merged.clone()
        }
    );
    workspaces.delete(&anna, "w1").await.unwrap();
    workspaces.delete(&anna, "w1").await.unwrap();
    assert_eq!(
        workspaces
            .save(&anna, change(Some(&original), renamed))
            .await
            .unwrap(),
        MyWorkspaceSaved::Deleted
    );
}

#[test]
fn first_pin_and_visit_merge_in_either_order() {
    let pin = json!({ "entryPoints": { "pinned": [1], "recent": [] } });
    let visit = json!({ "entryPoints": { "pinned": [], "recent": [2] } });
    let both = json!({ "entryPoints": { "pinned": [1], "recent": [2] } });
    let other_pin = json!({ "entryPoints": { "pinned": [3], "recent": [] } });
    for base in [json!({}), json!({ "entryPoints": {} })] {
        assert_eq!(merge(Some(&base), &pin, &visit).unwrap(), both);
        assert_eq!(merge(Some(&base), &visit, &pin).unwrap(), both);
        assert_eq!(merge(Some(&base), &pin, &other_pin), None);
    }
}

#[test]
fn merging_keeps_both_changes_and_removals() {
    let base = json!({
        "a": 1, "gone": 1, "updatedAt": "1",
        "entryPoints": { "pinned": [1], "recent": [1] },
    });
    let mine = json!({
        "a": 1, "updatedAt": "2",
        "entryPoints": { "pinned": [1], "recent": [2] },
    });
    let stored = json!({
        "a": 2, "gone": 1, "updatedAt": "3", "added": true,
        "entryPoints": { "pinned": [1, 3], "recent": [3] },
    });
    assert_eq!(
        merge(Some(&base), &mine, &stored).unwrap(),
        json!({
            "a": 2, "updatedAt": "2", "added": true,
            "entryPoints": { "pinned": [1, 3], "recent": [2] },
        })
    );
    let pinned = json!({ "entryPoints": { "pinned": [], "recent": [1] }, "a": 1, "gone": 1 });
    assert_eq!(merge(Some(&base), &pinned, &stored), None);
}

#[tokio::test]
async fn invalid_and_excessive_workspaces_are_refused() {
    let (workspaces, objects) = cluster();
    let anna = person("anna");
    let too_large = with(
        &document("w1", "Payments"),
        "notes",
        json!("x".repeat(MAX_WORKSPACE_BYTES)),
    );
    for document in [
        too_large,
        document("", "Payments"),
        document("a b", "Payments"),
        document(&"x".repeat(129), "Payments"),
        document("w1", " "),
    ] {
        assert!(
            workspaces
                .save(&anna, change(None, document))
                .await
                .is_err()
        );
    }
    let mut mismatched = change(None, document("w1", "Payments"));
    mismatched.id = "w2".into();
    assert!(workspaces.save(&anna, mismatched).await.is_err());
    assert!(objects.lock().unwrap().is_empty());

    for index in 0..MAX_WORKSPACES_PER_USER {
        workspaces
            .save(&anna, change(None, document(&format!("w{index}"), "One")))
            .await
            .unwrap();
    }
    let extra = change(None, document("extra", "One too many"));
    assert!(workspaces.save(&anna, extra.clone()).await.is_err());
    assert!(workspaces.save(&person("bo"), extra).await.is_ok());
}
