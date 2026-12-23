//! Every `GitOps` claim an object's metadata carries. A row shows one owner; a delivery trace has to
//! show competing ones.
use super::ownership::{
    ANNOTATION_ARGOCD_APP_NAME, ANNOTATION_ARGOCD_TRACKING_ID, LABEL_ARGOCD_APP_NAME,
    LABEL_FLUX_HELM_NAME, LABEL_FLUX_HELM_NAMESPACE, LABEL_FLUX_KUSTOMIZE_NAME,
    LABEL_FLUX_KUSTOMIZE_NAMESPACE, argo_app_from_tracking_id,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitOpsClaim {
    /// `argo` or `flux`.
    pub provider: &'static str,
    pub kind: &'static str,
    pub name: String,
    pub namespace: Option<String>,
    /// The label or annotation, as `metadata.annotations["..."]`.
    pub field: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct GitOpsClaims {
    pub claims: Vec<GitOpsClaim>,
    /// The Argo CD tracking annotation names another object, so it was copied here and is no claim.
    pub foreign_tracking_id: Option<String>,
}

/// Claims on the object `group`/`kind` with `metadata`, one per controller, strongest first.
pub fn git_ops_claims(metadata: &ObjectMeta, group: &str, kind: &str) -> GitOpsClaims {
    let value = |labels: bool, key: &str| {
        let map = if labels {
            metadata.labels.as_ref()
        } else {
            metadata.annotations.as_ref()
        };
        map.and_then(|map| map.get(key))
            .filter(|value| !value.trim().is_empty())
            .cloned()
    };
    let mut result = GitOpsClaims::default();
    let mut add = |provider, claim_kind, name: String, namespace: Option<String>, field| {
        let known = result.claims.iter().any(|claim: &GitOpsClaim| {
            claim.provider == provider
                && claim.kind == claim_kind
                && claim.name == name
                && claim.namespace == namespace
        });
        if !known {
            result.claims.push(GitOpsClaim {
                provider,
                kind: claim_kind,
                name,
                namespace,
                field,
            });
        }
    };

    let mut foreign = None;
    if let Some(id) = value(false, ANNOTATION_ARGOCD_TRACKING_ID)
        && let Some(app) = argo_app_from_tracking_id(&id)
    {
        if tracking_id_names(&id, metadata, group, kind) {
            add(
                "argo",
                "Application",
                app,
                None,
                annotation(ANNOTATION_ARGOCD_TRACKING_ID),
            );
        } else {
            foreign = Some(id);
        }
    }
    if let Some(app) = value(false, ANNOTATION_ARGOCD_APP_NAME) {
        add(
            "argo",
            "Application",
            app,
            None,
            annotation(ANNOTATION_ARGOCD_APP_NAME),
        );
    }
    if let Some(app) = value(true, LABEL_ARGOCD_APP_NAME) {
        add(
            "argo",
            "Application",
            app,
            None,
            label(LABEL_ARGOCD_APP_NAME),
        );
    }
    for (claim_kind, name_key, namespace_key) in [
        (
            "Kustomization",
            LABEL_FLUX_KUSTOMIZE_NAME,
            LABEL_FLUX_KUSTOMIZE_NAMESPACE,
        ),
        (
            "HelmRelease",
            LABEL_FLUX_HELM_NAME,
            LABEL_FLUX_HELM_NAMESPACE,
        ),
    ] {
        if let Some(name) = value(true, name_key) {
            add(
                "flux",
                claim_kind,
                name,
                value(true, namespace_key),
                label(name_key),
            );
        }
    }
    result.foreign_tracking_id = foreign;
    result
}

fn annotation(key: &str) -> String {
    format!("metadata.annotations[\"{key}\"]")
}

fn label(key: &str) -> String {
    format!("metadata.labels[\"{key}\"]")
}

/// Whether `<app>:<group>/<kind>:<namespace>/<name>` names this object, as Argo CD requires
/// before it treats the annotation as its own. An ID in another form is left to the controller's
/// report to confirm.
fn tracking_id_names(id: &str, metadata: &ObjectMeta, group: &str, kind: &str) -> bool {
    let mut parts = id.splitn(3, ':').skip(1);
    let (Some(group_kind), Some(object)) = (parts.next(), parts.next()) else {
        return true;
    };
    let (Some((id_group, id_kind)), Some((id_namespace, id_name))) =
        (group_kind.split_once('/'), object.split_once('/'))
    else {
        return true;
    };
    id_group == group
        && id_kind == kind
        && Some(id_name) == metadata.name.as_deref()
        // Argo CD writes the destination namespace here even for cluster-scoped objects.
        && metadata.namespace.as_deref().is_none_or(|namespace| namespace == id_namespace)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn deployment(annotations: &[(&str, &str)], labels: &[(&str, &str)]) -> ObjectMeta {
        let map = |entries: &[(&str, &str)]| {
            Some(
                entries
                    .iter()
                    .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                    .collect::<BTreeMap<_, _>>(),
            )
        };
        ObjectMeta {
            name: Some("api".into()),
            namespace: Some("prod".into()),
            annotations: map(annotations),
            labels: map(labels),
            ..Default::default()
        }
    }

    #[test]
    fn keeps_every_competing_controller() {
        let metadata = deployment(
            &[(
                ANNOTATION_ARGOCD_TRACKING_ID,
                "shop:apps/Deployment:prod/api",
            )],
            &[
                (LABEL_ARGOCD_APP_NAME, "shop"),
                (LABEL_FLUX_KUSTOMIZE_NAME, "apps"),
                (LABEL_FLUX_KUSTOMIZE_NAMESPACE, "flux-system"),
            ],
        );
        let claims = git_ops_claims(&metadata, "apps", "Deployment");
        let names: Vec<_> = claims
            .claims
            .iter()
            .map(|claim| {
                (
                    claim.provider,
                    claim.name.as_str(),
                    claim.namespace.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            names,
            [
                ("argo", "shop", None),
                ("flux", "apps", Some("flux-system"))
            ]
        );
        assert_eq!(claims.foreign_tracking_id, None);
    }

    #[test]
    fn a_copied_tracking_annotation_is_not_a_claim() {
        let id = "shop:apps/Deployment:staging/api";
        let metadata = deployment(&[(ANNOTATION_ARGOCD_TRACKING_ID, id)], &[]);
        let claims = git_ops_claims(&metadata, "apps", "Deployment");
        assert_eq!(claims.claims, []);
        assert_eq!(claims.foreign_tracking_id.as_deref(), Some(id));
    }
}
