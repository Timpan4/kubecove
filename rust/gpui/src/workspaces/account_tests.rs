//! Failure modes: opening a workspace counts as a change, a change drops what the desktop does
//! not show, and one workspace's port forwards reach another.

use super::*;

const SOURCE: &str = "remote";
const NOW: &str = "2026-12-25T09:00:00.000Z";

/// A web document with fields the desktop does not show, and one from a newer client.
fn stored() -> Value {
    json!({
        "id": "one",
        "name": "Payments",
        "scope": {
            "clusterContext": "kind-dev",
            "clusterGroup": { "id": "group-7", "name": "Both", "members": ["kind-dev", "kind-prod"] },
            "namespaces": ["payments"],
            "kinds": ["Pod", {
                "group": "cert-manager.io", "version": "v1", "apiVersion": "cert-manager.io/v1",
                "kind": "Certificate", "plural": "certificates", "namespaced": true,
                "shortNames": ["cert"],
            }],
            "argoAppFilter": "shop",
            "layout": "split",
        },
        "shortcuts": [{ "id": "s1", "name": "Mine", "view": "resources", "pinned": true }],
        "portForwards": [forward("api", 8080)],
        "rbacReviews": [],
        "entryPoints": { "pinned": [], "recent": [] },
        "namedViews": [],
        "createdAt": "2026-12-01T09:00:00.000Z",
        "updatedAt": "2026-12-02T09:00:00.000Z",
        "fromTheFuture": { "kept": true },
    })
}

fn forward(service: &str, port: u16) -> Value {
    json!({
        "id": format!("web-{service}"), "clusterContext": "kind-dev", "namespace": "payments",
        "serviceName": service, "servicePort": port, "localPort": 18080, "label": "API",
        "createdAt": "2026-12-01T09:00:00.000Z", "updatedAt": "2026-12-01T09:00:00.000Z",
    })
}

fn opened(stored: &Value) -> (Document, Link) {
    let mut document = Document::default();
    assert!(adopt(&mut document, 1, 1, stored, SOURCE));
    let mut link = Link::new("one".into(), NOW.into());
    link.settle(stored.clone(), &document, 1, SOURCE);
    (document, link)
}

#[test]
fn opening_a_workspace_is_not_a_change() {
    let (document, link) = opened(&stored());
    assert_eq!(document.workspaces[0].name, "Payments");
    assert_eq!(document.workspaces[0].contexts(), ["kind-dev", "kind-prod"]);
    assert!(link.change(&document, 1, SOURCE, NOW).is_none());
}

#[test]
fn a_change_sends_everything_else_as_it_was() {
    let stored = stored();
    let (mut document, link) = opened(&stored);
    document.workspaces[0].name = "Renamed".into();
    document.move_forward_presets(1, "Payments", "Renamed");
    let update = link.change(&document, 1, SOURCE, NOW).unwrap();
    let base = update.base.unwrap();
    assert_eq!(update.document["name"], "Renamed");
    assert_eq!(update.document["updatedAt"], NOW);
    for field in [
        "scope",
        "portForwards",
        "rbacReviews",
        "entryPoints",
        "namedViews",
    ] {
        assert_eq!(update.document[field], base[field], "{field}");
    }
    // The server keeps the fields that a client leaves out.
    assert!(update.document.get("createdAt").is_none());
    assert!(update.document.get("fromTheFuture").is_none());
    for field in ["scope", "portForwards"] {
        assert_eq!(update.document[field], stored[field], "{field}");
    }
}

#[test]
fn changing_the_scope_keeps_its_hidden_parts() {
    let (mut document, link) = opened(&stored());
    document.workspaces[0].namespaces = vec!["orders".into()];
    let scope = link.change(&document, 1, SOURCE, NOW).unwrap().document["scope"].clone();
    assert_eq!(scope["namespaces"], json!(["orders"]));
    assert_eq!(scope["argoAppFilter"], "shop");
    assert_eq!(scope["layout"], "split");
    assert_eq!(scope["clusterGroup"]["id"], "group-7");
    assert_eq!(scope["kinds"][1]["shortNames"], json!(["cert"]));

    document.workspaces[0].group.clear();
    let scope = link.change(&document, 1, SOURCE, NOW).unwrap().document["scope"].clone();
    assert!(scope.get("clusterGroup").is_none());
}

#[test]
fn a_new_workspace_can_be_opened_by_the_web() {
    let (document, _) = opened(&stored());
    let mut link = Link::new("two".into(), NOW.into());
    let update = link.change(&document, 1, SOURCE, NOW).unwrap();
    assert!(update.base.is_none());
    assert_eq!(update.document["id"], "two");
    assert_eq!(update.document["createdAt"], NOW);
    assert!(parse_web_workspace(&update.document).is_some());

    assert!(link.still_shows(&update, &document, 1, SOURCE));
    link.settle(update.document.clone(), &document, 1, SOURCE);
    assert!(link.change(&document, 1, SOURCE, NOW).is_none());
}

#[test]
fn a_change_during_a_save_starts_from_what_was_sent() {
    let (mut document, mut link) = opened(&stored());
    document.workspaces[0].namespaces = vec!["orders".into()];
    let first = link.change(&document, 1, SOURCE, NOW).unwrap();
    document.workspaces[0].namespaces = vec!["billing".into()];
    assert!(!link.still_shows(&first, &document, 1, SOURCE));
    link.sent(&first);
    let second = link.change(&document, 1, SOURCE, NOW).unwrap();
    assert_eq!(
        second.base.unwrap()["scope"]["namespaces"],
        json!(["orders"])
    );
}

#[test]
fn workspaces_with_one_name_share_forwards_until_the_last_one_goes() {
    let (mut document, mut link) = opened(&stored());
    let mut other = stored();
    other["id"] = json!("two");
    other["portForwards"] = json!([forward("web", 80)]);
    assert!(adopt(&mut document, 2, 2, &other, SOURCE));
    link.rebase(&document, 1, SOURCE);
    assert!(link.change(&document, 1, SOURCE, NOW).is_none());

    document.workspaces[1].name = "Other".into();
    document.move_forward_presets(2, "Payments", "Other");
    assert_eq!(document.saved_forward_presets.len(), 2);
    document.workspaces[1].name = "Payments".into();
    document.move_forward_presets(2, "Other", "Payments");
    assert_eq!(document.saved_forward_presets.len(), 1);

    forget(&mut document, 2, SOURCE);
    assert!(!document.saved_forward_presets.is_empty());
    forget(&mut document, 1, SOURCE);
    assert!(document.saved_forward_presets.is_empty());
    assert!(document.workspaces.is_empty() && document.workspace_documents.is_empty());
}

#[test]
fn an_unreadable_document_changes_nothing() {
    let (mut document, _) = opened(&stored());
    assert!(!adopt(
        &mut document,
        1,
        1,
        &json!({ "id": "one", "name": "x" }),
        SOURCE
    ));
    assert_eq!(document.workspaces[0].name, "Payments");
}
