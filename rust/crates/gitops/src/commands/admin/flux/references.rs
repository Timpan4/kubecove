//! What each Flux object refers to, and which references leave its namespace.
use super::controllers::Controllers;
use super::objects::Objects;
use crate::commands::delivery::flux::object::FluxObject;
use crate::commands::json::at;
use crate::models::FluxCrossNamespaceReference;
use serde_json::Value;

pub(super) struct Reference<'a> {
    pub(super) kind: &'a str,
    pub(super) namespace: &'a str,
    pub(super) name: &'a str,
    field: &'static str,
    /// The controller whose flag applies. No flag applies to `spec.dependsOn`: the controllers
    /// read a dependency in another namespace in any case.
    checked_by: Option<&'static str>,
}

impl Reference<'_> {
    pub(super) fn is_source(&self) -> bool {
        self.field == "spec.sourceRef"
    }
}

/// The references of `object` that a tenant boundary or a source failure can follow.
pub(super) fn of<'a>(object: &'a FluxObject<'_>) -> Vec<Reference<'a>> {
    // The field, the kind it has without one, and the controller that checks it.
    let fields: &[(&str, &'static str, &'static str, Option<&'static str>)] =
        match object.reference.kind.as_str() {
            "Kustomization" => &[
                (
                    "/spec/sourceRef",
                    "spec.sourceRef",
                    "",
                    Some("kustomize-controller"),
                ),
                ("/spec/dependsOn", "spec.dependsOn", "Kustomization", None),
            ],
            "HelmRelease" => &[
                (
                    "/spec/chart/spec/sourceRef",
                    "spec.chart.spec.sourceRef",
                    "HelmRepository",
                    Some("helm-controller"),
                ),
                (
                    "/spec/chartRef",
                    "spec.chartRef",
                    "",
                    Some("helm-controller"),
                ),
                ("/spec/dependsOn", "spec.dependsOn", "HelmRelease", None),
            ],
            "HelmChart" => &[("/spec/sourceRef", "spec.sourceRef", "HelmRepository", None)],
            "ImagePolicy" => &[(
                "/spec/imageRepositoryRef",
                "spec.imageRepositoryRef",
                "ImageRepository",
                Some("image-reflector-controller"),
            )],
            "ImageUpdateAutomation" => &[(
                "/spec/sourceRef",
                "spec.sourceRef",
                "GitRepository",
                Some("image-automation-controller"),
            )],
            "Alert" => &[(
                "/spec/eventSources",
                "spec.eventSources",
                "",
                Some("notification-controller"),
            )],
            "Receiver" => &[(
                "/spec/resources",
                "spec.resources",
                "",
                Some("notification-controller"),
            )],
            "ArtifactGenerator" => &[("/spec/sources", "spec.sources", "", Some("source-watcher"))],
            _ => &[],
        };
    let own = object.reference.namespace.as_deref().unwrap_or_default();
    let mut found = Vec::new();
    for &(path, field, default_kind, checked_by) in fields {
        let values = match at(&object.data, path) {
            Some(Value::Array(items)) => items.as_slice(),
            Some(value) => std::slice::from_ref(value),
            None => continue,
        };
        for value in values {
            let part = |path: &str| {
                at(value, path)
                    .and_then(Value::as_str)
                    .filter(|part| !part.is_empty())
            };
            let Some(name) = part("/name") else {
                continue;
            };
            found.push(Reference {
                kind: part("/kind").unwrap_or(default_kind),
                namespace: part("/namespace").unwrap_or(own),
                name,
                field,
                checked_by,
            });
        }
    }
    found
}

pub(super) fn cross_namespace(
    objects: &Objects,
    controllers: &Controllers,
) -> Vec<FluxCrossNamespaceReference> {
    let mut rows = Vec::new();
    for object in objects.all() {
        for reference in of(object) {
            if object.reference.namespace.as_deref() == Some(reference.namespace) {
                continue;
            }
            rows.push(FluxCrossNamespaceReference {
                object: object.reference.clone(),
                target: objects.reference(reference.kind, reference.namespace, reference.name),
                field: reference.field.to_owned(),
                blocked: match reference.checked_by {
                    Some(component) => controllers.refs_blocked(component),
                    None => Some(false),
                },
            });
        }
    }
    rows
}
