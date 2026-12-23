use super::*;
use kubecove_lib::models::DeliveryPod;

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

#[test]
fn a_reference_opens_only_the_kind_of_its_own_api_group() {
    let release = object_resource(&object(
        Some("helm.toolkit.fluxcd.io/v2beta2"),
        "HelmRelease",
    ))
    .unwrap();
    assert_eq!(release.cluster, "production");
    assert_eq!(
        release.api_version.as_deref(),
        Some("helm.toolkit.fluxcd.io/v2beta2")
    );
    assert_eq!(release.plural.as_deref(), Some("helmreleases"));
    assert_eq!(release.uid.as_deref(), Some("uid-1"));
    // The same kind names in another group are other objects.
    for (api_version, kind) in [
        ("helm.example.test/v1", "HelmRelease"),
        ("app.k8s.io/v1beta1", "Application"),
        ("serving.example.test/v1", "Deployment"),
    ] {
        assert!(object_resource(&object(Some(api_version), kind)).is_none());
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

#[test]
fn a_custom_application_has_no_delivery_section() {
    let resource = |api_version: &str| {
        let mut resource =
            object_resource(&object(Some("argoproj.io/v1alpha1"), "Application")).unwrap();
        resource.api_version = Some(api_version.into());
        resource
    };
    assert!(target(&resource("argoproj.io/v1alpha1"), None).is_some());
    assert!(target(&resource("app.k8s.io/v1beta1"), None).is_none());
}
