//! The live objects that a review compares with the manifests.
use super::objects::{Key, Kind, Kinds, READ_CONCURRENCY, Target, connection_failed};
use crate::commands::helpers::resource_json_value;
use crate::models::AppError;
use futures_util::{StreamExt as _, stream};
use kube::{Client, api::DynamicObject};
use kubecove_kube::commands::helpers::write_outcome::plain_error;
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) struct Cluster {
    kinds: Kinds,
    namespace: String,
    /// `Err` says why the object could not be read.
    live: BTreeMap<Key, Result<Option<DynamicObject>, String>>,
    gap: Option<String>,
}

impl Cluster {
    /// Reads every object that `objects` names. `crds` are created before they are needed.
    pub(super) async fn read(
        client: &Client,
        objects: &[&Value],
        crds: &[Value],
        namespace: &str,
    ) -> Result<Self, AppError> {
        let kinds = Kinds::read(client, objects.iter().copied(), crds).await?;
        let mut targets: BTreeMap<Key, Target> = BTreeMap::new();
        let mut gap = None;
        for object in objects {
            match kinds.target(object, namespace) {
                Ok(target) => {
                    targets.entry(target.key()).or_insert(target);
                }
                Err(reason) if matches!(kinds.of(object), Kind::Unavailable(_)) => {
                    gap.get_or_insert(reason);
                }
                Err(_) => {}
            }
        }
        let answers: Vec<_> = stream::iter(targets)
            .map(|(key, target)| async move {
                let answer = target.api(client).get_opt(&target.name).await;
                (key, target, answer)
            })
            .buffer_unordered(READ_CONCURRENCY)
            .collect()
            .await;
        let mut live = BTreeMap::new();
        for (key, target, answer) in answers {
            let answer = match answer {
                Ok(object) => Ok(object),
                Err(error) => {
                    let error = plain_error(error);
                    if connection_failed(error.kind) {
                        return Err(error);
                    }
                    let reason = format!("Could not read {}: {}", target.title(), error.message);
                    gap.get_or_insert_with(|| reason.clone());
                    Err(reason)
                }
            };
            live.insert(key, answer);
        }
        Ok(Self {
            kinds,
            namespace: namespace.to_owned(),
            live,
            gap,
        })
    }

    pub(super) fn target(&self, object: &Value) -> Result<Target, String> {
        self.kinds.target(object, &self.namespace)
    }

    /// The kind comes from a CRD that does not exist yet.
    pub(super) fn is_planned(&self, object: &Value) -> bool {
        matches!(self.kinds.of(object), Kind::Planned { .. })
    }

    pub(super) fn is_missing(&self, object: &Value) -> bool {
        matches!(self.kinds.of(object), Kind::Missing)
    }

    pub(super) fn find(&self, target: &Target) -> Result<Option<&DynamicObject>, String> {
        match self.live.get(&target.key()) {
            Some(Ok(object)) => Ok(object.as_ref()),
            Some(Err(reason)) => Err(reason.clone()),
            None => Err(format!("{} was not read.", target.title())),
        }
    }

    pub(super) fn values(&self) -> Result<Vec<Value>, AppError> {
        self.live
            .values()
            .filter_map(|answer| answer.as_ref().ok()?.as_ref())
            .map(resource_json_value)
            .collect()
    }

    /// Why the live objects are not complete evidence.
    pub(super) fn gap(&self) -> Option<String> {
        self.gap.as_ref().map(|reason| {
            let reason = reason.trim_end_matches('.');
            format!("{reason}. The release can have an owner that is not shown.")
        })
    }
}

pub(super) async fn get(
    client: &Client,
    target: &Target,
) -> Result<Option<DynamicObject>, AppError> {
    target
        .api(client)
        .get_opt(&target.name)
        .await
        .map_err(|error| {
            let error = plain_error(error);
            AppError::new(
                format!("Could not read {}: {}", target.title(), error.message),
                error.kind,
            )
        })
}
