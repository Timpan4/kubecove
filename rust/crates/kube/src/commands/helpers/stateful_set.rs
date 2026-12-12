use crate::models::{AppError, AppErrorKind};
use k8s_openapi::api::apps::v1::StatefulSet;
use kube::core::{ObjectMeta, Selector};

/// The selector narrows a namespaced list. Only a controlling owner reference
/// to the same incarnation of the `StatefulSet` establishes ownership.
pub struct StatefulSetTarget {
    name: String,
    uid: String,
    pub selector: String,
}

impl StatefulSetTarget {
    pub fn from_set(set: &StatefulSet) -> Result<Self, AppError> {
        let required = |value: &Option<String>| {
            value
                .as_ref()
                .filter(|s| !s.trim().is_empty())
                .cloned()
                .ok_or_else(|| {
                    AppError::new(
                        "StatefulSet is missing its name or UID",
                        AppErrorKind::Cluster,
                    )
                })
        };
        let selector = Selector::try_from(set.spec.selector.clone())
            .ok()
            .filter(|s| !s.selects_all())
            .ok_or_else(|| {
                AppError::new(
                    "Invalid or empty StatefulSet selector",
                    AppErrorKind::Validation,
                )
            })?;
        Ok(Self {
            name: required(&set.metadata.name)?,
            uid: required(&set.metadata.uid)?,
            selector: selector.to_string(),
        })
    }

    pub fn owns(&self, metadata: &ObjectMeta) -> bool {
        metadata.owner_references.iter().flatten().any(|owner| {
            owner.controller == Some(true)
                && owner.api_version == "apps/v1"
                && owner.kind == "StatefulSet"
                && owner.name == self.name
                && owner.uid == self.uid
        })
    }
}
