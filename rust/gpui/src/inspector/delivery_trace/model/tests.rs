use super::*;
use kubecove_lib::models::DeliveryPod;
use serde_json::json;

/// A trace of one suspended HelmRelease whose report leaves it in `state`.
fn suspended(state: &str) -> DeliveryTrace {
    let release = json!({
        "cluster": "production", "apiVersion": "helm.toolkit.fluxcd.io/v2",
        "kind": "HelmRelease", "namespace": "shop", "name": "web"
    });
    let evidence = json!({ "basis": "declared", "object": release, "field": "spec.suspend" });
    serde_json::from_value(json!({
        "cluster": "production", "readAt": "2026-06-29T10:00:00Z", "target": release,
        "identity": "verified", "ownerChain": [], "state": state, "summary": "",
        "claims": [], "claimsConflict": false, "workloads": [], "gaps": [],
        "controllers": [{
            "provider": "flux", "object": release, "state": state, "statuses": [], "sources": [],
            "destination": { "state": "sameCluster", "label": "", "evidence": evidence },
            "revisions": [], "managedBy": [], "managedWorkloads": [], "gaps": [],
            "blockers": [{
                "kind": "suspended", "intentional": true, "message": "HelmRelease shop/web is suspended",
                "evidence": [evidence], "inspect": release
            }]
        }]
    }))
    .unwrap()
}

#[test]
fn a_blocker_claims_a_hold_only_when_a_change_waits() {
    let blocker = |state| {
        let view = view(&suspended(state), TimestampTimezone::Utc);
        let blocker = view.blockers.into_iter().next().unwrap();
        (blocker.title, blocker.neutral, blocker.note.is_some())
    };
    assert_eq!(
        blocker("held"),
        ("Held on purpose · suspended".into(), true, false)
    );
    assert_eq!(blocker("unverified"), ("Suspended".into(), true, true));
}

#[test]
fn only_hashes_are_cut_and_the_full_text_stays_available() {
    let (commit, digest) = (
        "82ca371d5e6f70819a2b3c4d5e6f708192a3b4c5",
        "4e1f9ac2".repeat(8),
    );
    for (full, short) in [
        (format!("main@sha1:{commit}"), "main@sha1:82ca371d"),
        (format!("sha256:{digest}"), "sha256:4e1f9ac24e1f"),
        (
            format!("é {commit}, then {digest}"),
            "é 82ca371d, then 4e1f9ac24e1f",
        ),
    ] {
        assert_eq!(short_hashes(&full), short);
        assert_eq!(FullText::of("revision", &full).unwrap().value, full);
    }
    assert_eq!(short_hashes(&format!("at {commit}.")), "at 82ca371d.");
    // The last ones are names of other objects.
    for kept in [
        "release-2026-deadbeef",
        "1.4.2",
        "",
        &format!("ConfigMap shop/cache-{}", "a".repeat(41)),
        &format!("cache-{commit}"),
        &"a".repeat(41),
    ] {
        assert!(FullText::of("revision", kept).is_none(), "{kept}");
    }
}

fn object(api_version: Option<&str>, kind: &str) -> DeliveryObjectRef {
    DeliveryObjectRef {
        cluster: "production".into(),
        api_version: api_version.map(str::to_owned),
        kind: kind.into(),
        namespace: Some("shop".into()),
        name: "web".into(),
        uid: Some("uid-1".into()),
    }
}

// Failure mode: after an in-place edit the Pod spec's image is shown as running, with the
// digest of the image that still runs.
#[test]
fn a_running_image_is_the_reported_one_and_a_spec_image_reads_as_declared() {
    let pod = |image: &str, reported: Option<&str>| DeliveryPod {
        object: object(Some("v1"), "Pod"),
        ready: true,
        revision: None,
        containers: vec![DeliveryContainer {
            name: "app".into(),
            init: false,
            image: image.into(),
            reported_image: reported.map(str::to_owned),
            image_id: None,
            ready: reported == Some("web:1"),
            reason: None,
        }],
    };
    let section = workload_section(&DeliveryWorkload {
        object: object(Some("v1"), "Pod"),
        template_images: Vec::new(),
        pods: vec![
            pod("web:2", Some("web:1")),
            pod("web:1", Some("web:1")),
            pod("web:1", None),
            pod("web:1", Some("sha256:0123")),
        ],
        pods_truncated: false,
        rollout: DeliveryRollout::Complete,
    });
    let [running, declared] = section.facts.as_slice() else {
        panic!("one row for the reported image and one for the declared");
    };
    assert_eq!(running.value, "web:1");
    assert_eq!(
        running.note.as_deref(),
        Some("Container ready in 2 Pods. Digest not reported.")
    );
    assert_eq!(running.evidence.len(), 1);
    assert_eq!(declared.value, "web:1");
    assert_eq!(
        declared.note.as_deref(),
        Some(
            "Container not ready in 2 Pods. Image name declared, not reported. Digest not reported."
        )
    );
    assert_eq!(
        declared.evidence[0],
        "Declared · Pod shop/web, Pod shop/web · spec.containers[app]"
    );
}
