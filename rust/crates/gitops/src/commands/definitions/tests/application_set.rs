use super::*;
use crate::models::{DefinitionBasis, DefinitionEvaluator, DefinitionPartialKind};

fn set(spec: &Value) -> Value {
    let mut whole = json!({
        "template": {
            "metadata": { "name": "tenant-{{tenant}}" },
            "spec": app_spec("tenant-{{tenant}}"),
        },
    });
    merge(&mut whole, spec);
    definition("ApplicationSet", "tenants", &whole)
}

fn tenants(names: &[&str]) -> Value {
    let elements: Vec<_> = names.iter().map(|name| json!({ "tenant": name })).collect();
    json!({ "generators": [{ "list": { "elements": elements } }] })
}

/// An Application that the live `ApplicationSet` generated.
fn child(name: &str) -> Value {
    let mut child = definition("Application", name, &app_spec(name));
    merge(
        &mut child["metadata"],
        &json!({
            "finalizers": ["resources-finalizer.argocd.argoproj.io"],
            "ownerReferences": [{
                "apiVersion": "argoproj.io/v1alpha1", "kind": "ApplicationSet", "name": "tenants",
                "uid": "ApplicationSet-tenants", "controller": true,
            }],
        }),
    );
    child
}

#[tokio::test]
async fn names_every_application_that_the_new_generators_add_change_and_remove() {
    let mut stale = child("tenant-b");
    stale["spec"]["source"]["targetRevision"] = json!("old");
    let lab = Lab::new(&[
        project(),
        set(&tenants(&["a", "b", "c"])),
        child("tenant-a"),
        stale,
        child("tenant-c"),
        definition("Application", "unrelated", &app_spec("tenant-x")),
    ]);
    let preview = lab
        .preview(&draft_of(&[set(&tenants(&["a", "b", "d"]))]))
        .await
        .unwrap();
    assert_eq!(
        effects(&preview),
        [
            "Unchanged Application tenant-a",
            "Changed Application tenant-b",
            "Added Application tenant-d",
            "Removed Application tenant-c",
        ]
    );
    assert!(preview.targets_complete);
    assert_eq!(preview.direct_blocked_reason, None);
    let removed = preview.targets.last().unwrap();
    assert_eq!(
        removed.destination.as_deref(),
        Some("in-cluster / tenant-c")
    );
    assert_eq!(
        removed.reason.as_deref(),
        Some("Argo CD also deletes what it delivered")
    );
    let request = draft_of(&[set(&tenants(&["a", "b", "d"]))]);
    let plan = lab
        .review(&request, &preview.target_digest)
        .await
        .unwrap()
        .plan;
    assert!(
        plan.notices
            .iter()
            .any(|notice| notice.starts_with("Removed: Application ")
                && notice.ends_with("/tenant-c · Argo CD also deletes what it delivered"))
    );
    let basis = |name: &str| {
        let found = preview
            .differences
            .iter()
            .find(|entry| entry.object.name == name);
        found.unwrap().basis
    };
    assert_eq!(basis("tenants"), DefinitionBasis::ServerDryRun);
    assert_eq!(basis("tenant-d"), DefinitionBasis::LocalRender);
    assert_eq!(basis("tenant-c"), DefinitionBasis::ObservedLive);
}

#[tokio::test]
async fn the_applications_policy_decides_what_the_controller_leaves_alone() {
    for (policy, expected) in [
        ("create-only", ["Unchanged", "Preserved"]),
        ("create-update", ["Changed", "Preserved"]),
        ("create-delete", ["Unchanged", "Removed"]),
        ("sync", ["Changed", "Removed"]),
    ] {
        let lab = Lab::new(&[
            project(),
            set(&tenants(&["a", "b"])),
            child("tenant-a"),
            child("tenant-b"),
        ]);
        let mut spec = tenants(&["a"]);
        spec["syncPolicy"] = json!({ "applicationsSync": policy });
        spec["template"] = json!({ "metadata": { "labels": { "tier": "gold" } } });
        let preview = lab.preview(&draft_of(&[set(&spec)])).await.unwrap();
        let found = effects(&preview);
        let effects: Vec<_> = found
            .iter()
            .filter_map(|line| line.split(' ').next())
            .collect();
        assert_eq!(effects, expected, "{policy}");
    }
}

#[tokio::test]
async fn renders_matrices_go_templates_and_rollout_steps_like_argo_cd() {
    let lab = Lab::new(&[project()]);
    let mut spec = json!({
        "goTemplate": true,
        "generators": [{ "matrix": { "generators": [
            { "list": { "elements": [{ "tenant": { "name": "a" } }, { "tenant": { "name": "b" } }] } },
            { "list": { "elements": [{ "ring": 1 }, { "ring": 2 }] } },
        ] } }],
        "strategy": { "type": "RollingSync", "rollingSync": { "steps": [
            { "matchExpressions": [{ "key": "ring", "operator": "In", "values": ["1"] }] },
            { "matchExpressions": [{ "key": "ring", "operator": "NotIn", "values": ["1"] }] },
        ] } },
    });
    spec["template"] = json!({
        "metadata": { "name": "{{ .tenant.name }}-{{.ring}}", "labels": { "ring": "{{.ring}}" } },
        "spec": { "destination": { "namespace": "tenant-{{ .tenant.name }}" } },
    });
    let preview = lab.preview(&draft_of(&[set(&spec)])).await.unwrap();
    assert_eq!(errors(&preview), [""; 0]);
    let found: Vec<_> = preview.targets[1..]
        .iter()
        .map(|target| {
            (
                target.object.name.as_str(),
                target.destination.as_deref().unwrap(),
                target.rollout_group.as_deref().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            ("a-1", "in-cluster / tenant-a", "Step 1"),
            ("a-2", "in-cluster / tenant-a", "Step 2"),
            ("b-1", "in-cluster / tenant-b", "Step 1"),
            ("b-2", "in-cluster / tenant-b", "Step 2"),
        ]
    );
}

#[tokio::test]
async fn never_guesses_the_applications_of_generators_that_need_argo_cd() {
    let list = json!({ "list": { "elements": [{ "tenant": "a" }] } });
    let mut selected = list.clone();
    selected["selector"] = json!({ "matchLabels": { "tenant": "a" } });
    for spec in [
        json!({ "generators": [{ "git": { "repoURL": "https://git.example.com/apps" } }] }),
        json!({ "generators": [{ "clusters": {} }] }),
        json!({ "generators": [selected] }),
        json!({ "generators": [list], "templatePatch": "metadata: {}" }),
        json!({ "generators": [list], "goTemplate": true, "template": { "metadata": { "name": "{{ .tenant | lower }}" } } }),
        json!({ "generators": [{ "matrix": { "generators": [list, { "list": { "elements": [{ "path": "{{tenant}}" }] } }] } }] }),
    ] {
        let lab = Lab::new(&[project(), set(&tenants(&["a"])), child("tenant-a")]);
        let preview = lab.preview(&draft_of(&[set(&spec)])).await.unwrap();
        let generation = preview.generation.as_ref().unwrap();
        assert_eq!(
            generation.evaluator,
            DefinitionEvaluator::NeedsServer,
            "{spec}"
        );
        assert_eq!(effects(&preview), ["Unknown Application tenant-a"]);
        assert!(!preview.targets_complete);
        assert!(preview.direct_blocked_reason.is_some());
        assert!(
            preview
                .partial
                .iter()
                .any(|partial| partial.kind == DefinitionPartialKind::NeedsServer)
        );
        assert!(
            preview
                .differences
                .iter()
                .any(|entry| { entry.withheld_reason.is_some() && entry.after_yaml.is_none() })
        );
    }
}

/// Without the limits, the first two ask for billions of maps and end the process.
#[tokio::test]
async fn a_small_draft_cannot_grow_without_limit() {
    let list = |count: usize| json!({ "list": { "elements": vec![json!({}); count] } });
    let matrix =
        |first: &Value, second: &Value| json!({ "matrix": { "generators": [first, second] } });
    let keyed = |key: &str, count: usize| {
        let elements: Vec<_> = (0..count)
            .map(|index| json!({ key: index.to_string() }))
            .collect();
        json!({ "list": { "elements": elements } })
    };
    let many = "more than 500 Applications";
    let large = "too large for KubeCove to evaluate";
    let mut long_texts = keyed("tenant", 400);
    long_texts["list"]["elements"][0]["text"] = json!("x".repeat(100_000));
    for (generators, label, why) in [
        (json!([matrix(&list(80_000), &list(80_000))]), "", many),
        (json!([list(80_000)]), "", many),
        (
            json!([matrix(
                &matrix(&keyed("a", 20), &keyed("b", 20)),
                &matrix(&keyed("c", 20), &keyed("tenant", 20)),
            )]),
            "",
            many,
        ),
        (json!([keyed("tenant", 300), keyed("other", 300)]), "", many),
        // One long parameter in every combination.
        (
            json!([matrix(
                &json!({ "list": { "elements": [{ "text": "x".repeat(200_000) }] } }),
                &keyed("tenant", 400),
            )]),
            "",
            large,
        ),
        // One long parameter many times in one Application.
        (json!([long_texts]), "{{text}}", large),
        // A long template for every Application.
        (json!([keyed("tenant", 400)]), "x", large),
    ] {
        let label = label.repeat(if label == "x" { 200_000 } else { 500 });
        let spec = json!({
            "generators": generators,
            "template": { "metadata": { "annotations": { "text": label } } },
        });
        let lab = Lab::new(&[project()]);
        let preview = lab.preview(&draft_of(&[set(&spec)])).await.unwrap();
        let generation = preview.generation.unwrap();
        assert_eq!(generation.evaluator, DefinitionEvaluator::NeedsServer);
        assert!(generation.message.contains(why), "{}", generation.message);
        assert!(!preview.targets_complete);
        assert!(preview.direct_blocked_reason.is_some());
    }
}

#[tokio::test]
async fn says_that_the_controller_can_have_another_policy_when_the_result_depends_on_it() {
    let live = [
        project(),
        set(&tenants(&["a", "b"])),
        child("tenant-a"),
        child("tenant-b"),
    ];
    // No draft sets a policy.
    for (names, expected) in [(&["a"][..], true), (&["a", "b", "c"][..], false)] {
        let lab = Lab::new(&live);
        let preview = lab
            .preview(&draft_of(&[set(&tenants(names))]))
            .await
            .unwrap();
        let warned = preview
            .issues
            .iter()
            .any(|issue| issue.message.contains("can have its own policy"));
        assert_eq!(warned, expected, "{names:?}");
        assert_eq!(preview.direct_blocked_reason, None);
    }
}

#[tokio::test]
async fn refuses_applications_that_argo_cd_would_refuse() {
    let mut taken = child("tenant-a");
    taken["metadata"]["ownerReferences"][0]["uid"] = json!("another");
    let lab = Lab::new(&[project(), taken]);
    let preview = lab
        .preview(&draft_of(&[set(&tenants(&["a"]))]))
        .await
        .unwrap();
    assert_eq!(
        errors(&preview),
        ["ApplicationSet tenants already generates an Application with this name."]
    );
    for (names, message) in [(&["a", "a"][..], "twice"), (&["A"][..], "invalid name")] {
        let lab = Lab::new(&[project()]);
        let preview = lab
            .preview(&draft_of(&[set(&tenants(names))]))
            .await
            .unwrap();
        assert!(errors(&preview)[0].contains(message), "{names:?}");
        assert!(preview.direct_blocked_reason.is_some());
    }
}

#[tokio::test]
async fn applications_that_cannot_be_listed_leave_the_target_set_open() {
    let lab = Lab::new(&[project(), set(&tenants(&["a"]))]);
    lab.cluster().unreadable = vec!["applications"];
    let preview = lab
        .preview(&draft_of(&[set(&tenants(&["a", "b"]))]))
        .await
        .unwrap();
    assert!(!preview.targets_complete);
    assert!(preview.direct_blocked_reason.is_some());
    assert_eq!(preview.partial[0].kind, DefinitionPartialKind::Unreadable);
}
