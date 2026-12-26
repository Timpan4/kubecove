use super::*;
use serde_json::json;

fn argo(instance: serde_json::Value) -> ArgoAdminInstance {
    serde_json::from_value(instance).unwrap()
}

fn labels(sections: &[Section], title: &str) -> Vec<String> {
    let section = sections.iter().find(|section| section.title == title);
    section
        .map(|section| section.rows.iter().map(Row::label).collect())
        .unwrap_or_default()
}

fn access() -> serde_json::Value {
    json!({ "allowed": true, "requiredPermission": "list secrets in argocd" })
}

#[test]
fn failing_rows_lead_and_hidden_users_are_never_counted_as_all() {
    let repository = |name: &str, state: &str, hidden: bool| {
        let mut dependents = json!({ "objects": [] });
        if hidden {
            dependents["hidden"] = json!({ "message": "More may exist." });
        }
        json!({
            "role": "repository", "name": name, "url": format!("https://{name}.test"),
            "repositoryType": "git", "connection": { "state": state, "detail": "It fails." },
            "dependents": dependents,
        })
    };
    let sections = argo_sections(&argo(json!({
        "namespace": "argocd", "access": access(), "destinations": [], "projects": [],
        "repositories": [repository("quiet", "working", true), repository("broken", "failing", false)],
    })));
    assert_eq!(
        labels(&sections, REPOSITORIES),
        [
            "broken · https://broken.test · git · Failing · Used by 0",
            "quiet · https://quiet.test · git · Working · Used by at least 0",
        ]
    );
    let notes: Vec<_> = sections[0]
        .rows
        .iter()
        .map(|row| row.notes.clone())
        .collect();
    assert_eq!(notes, [["It fails."], ["More may exist."]]);
    let titles: Vec<_> = sections.iter().map(|section| section.title).collect();
    assert_eq!(
        titles,
        [REPOSITORIES, DESTINATIONS, PROJECTS],
        "only a section that offers a registration shows without rows"
    );
}

#[test]
fn unreadable_configuration_is_not_called_missing() {
    let sections = argo_sections(&argo(json!({
        "namespace": "argocd", "access": access(),
        "repositories": [], "destinations": [], "projects": [],
        "signIn": { "state": "unreadable", "types": [] },
        "notifications": { "state": "notConfigured", "services": [], "triggers": [], "templates": 0 },
    })));
    assert_eq!(
        labels(&sections, "Configuration"),
        ["Sign-in · Not readable", "Notifications · Not configured"]
    );
}

#[test]
fn flux_facts_that_were_not_read_say_so() {
    let object =
        json!({ "cluster": "lab", "kind": "Kustomization", "namespace": "team", "name": "app" });
    let inventory: FluxAdminInventory = serde_json::from_value(json!({
        "cluster": "lab", "readAt": "2026-06-29T09:12:00Z", "state": "incomplete", "access": access(),
        "controllers": [{ "component": "helm-controller", "namespace": "flux-system" }],
        "missingKinds": [], "unknownKinds": ["Kustomization"], "latency": [], "sourceFailures": [],
        "tenants": [{ "namespace": "team", "objects": 1, "identity": "notKnown", "detail": "Not known, because of a gap." }],
        "crossNamespace": [{ "object": object, "target": object, "field": "spec.sourceRef" }],
        "impersonation": [{
            "namespace": "team", "serviceAccount": "deployer", "defaulted": true, "objects": [object],
        }],
        "readGaps": [{ "permission": "list serviceaccounts", "namespace": null, "outcome": "denied" }],
    }))
    .unwrap();
    let sections = flux_sections(&inventory, str::to_owned);
    assert_eq!(
        labels(&sections, "Controllers"),
        ["helm-controller · Version unknown · Cross-namespace references not known"]
    );
    assert_eq!(
        labels(&sections, "Tenants"),
        ["team · Not known · 1 object · Not known, because of a gap."]
    );
    assert_eq!(
        labels(&sections, "Cross-namespace references"),
        ["Kustomization team/app · Kustomization team/app · spec.sourceRef · Not known"]
    );
    assert_eq!(
        labels(&sections, "Service accounts"),
        ["team/deployer · Not checked · Controller default · Used by 1"]
    );
    assert_eq!(
        flux_notes(&inventory),
        [
            "API discovery did not answer for: Kustomization",
            "Denied: list serviceaccounts in all namespaces",
        ]
    );
}

#[test]
fn a_project_shows_who_may_do_what() {
    let roles: Vec<_> = (1..=7)
        .map(|number| json!({ "name": format!("r{number}"), "policies": [], "groups": [], "tokens": 0 }))
        .collect();
    let mut entry: ArgoAdminProject = serde_json::from_value(json!({
        "object": { "cluster": "lab", "kind": "AppProject", "namespace": "argocd", "name": "shop" },
        "resourceVersion": "1", "description": "", "sourceRepos": [], "destinations": [], "roles": roles,
        "orphans": { "enabled": true, "warns": true, "ignored": 0, "reporting": 2 },
        "dependents": { "objects": [] },
    }))
    .unwrap();
    entry.roles[0].policies = vec![
        "p, proj:shop:r1, applications, sync, shop/*, allow".into(),
        "p, proj:shop:r1, applications, delete, shop/*, deny".into(),
        "g, admins".into(),
    ];
    entry.roles[0].groups = vec!["ops".into(), "leads".into()];
    entry.roles[0].tokens = 2;
    assert_eq!(
        project(&entry).notes,
        [
            "Role r1: sync applications shop/*, not delete applications shop/*, g, admins · groups ops, leads · 2 tokens",
            "Role r2: no policy",
            "Role r3: no policy",
            "Role r4: no policy",
            "Role r5: no policy",
            "2 more roles",
            "2 Applications with orphaned resources",
        ]
    );
}

#[test]
fn flux_source_failures_lead_and_unknown_facts_are_warnings() {
    let object = |name: &str| json!({ "cluster": "lab", "kind": "Kustomization", "namespace": "team", "name": name });
    let reference = |name: &str, blocked: Option<bool>| {
        let mut reference =
            json!({ "object": object(name), "target": object("base"), "field": "spec.sourceRef" });
        if let Some(blocked) = blocked {
            reference["blocked"] = json!(blocked);
        }
        reference
    };
    let inventory: FluxAdminInventory = serde_json::from_value(json!({
        "cluster": "lab", "readAt": "2026-06-29T09:12:00Z", "state": "ready", "access": access(),
        "controllers": [{ "component": "helm-controller", "namespace": "flux-system" }],
        "missingKinds": [], "unknownKinds": [], "latency": [], "tenants": [], "readGaps": [],
        "sourceFailures": [{
            "object": object("base"), "message": "refused", "dependents": { "objects": [] },
        }],
        "crossNamespace": [
            reference("allowed", Some(false)), reference("unknown", None), reference("blocked", Some(true)),
        ],
        "impersonation": [{
            "namespace": "team", "serviceAccount": "deployer", "defaulted": false, "objects": [],
        }],
        "operator": {
            "instances": [{ "object": object("flux"), "components": [] }], "resourceSets": [],
        },
    }))
    .unwrap();
    let sections = flux_sections(&inventory, str::to_owned);
    // 0 is an error, 1 a warning and 2 neither.
    let ranks: Vec<(_, Vec<_>)> = sections
        .iter()
        .map(|section| (section.title, section.rows.iter().map(Row::rank).collect()))
        .collect();
    assert_eq!(
        ranks,
        [
            ("Source failures", vec![0]),
            ("Controllers", vec![2]),
            ("Cross-namespace references", vec![0, 1, 2]),
            ("Service accounts", vec![1]),
            ("Flux Operator", vec![1]),
        ]
    );
}
