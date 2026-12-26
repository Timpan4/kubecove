//! Accounts, Secrets and `ConfigMaps` that definitions name. A Secret is only looked up by its
//! metadata, so its values never reach this process, and a `ConfigMap` leaves only its key names.
use super::super::live::{Reader, unread};
use super::Key;
use crate::models::{AppError, DefinitionPartial, DefinitionPartialKind};
use k8s_openapi::api::core::v1::{ConfigMap, Secret, ServiceAccount};
use kube::api::{Api, ObjectMeta};
use kubecove_kube::commands::helpers::validate_path_segment;
use kubecove_kube::commands::list_projection::bounded_join_all;
use std::collections::{BTreeMap, BTreeSet};

const MAX_LOOKUPS: usize = 100;
const CONCURRENT_LOOKUPS: usize = 8;

pub(super) enum Lookup {
    Missing,
    Unread(DefinitionPartial),
    Found {
        version: String,
        /// Absent for anything but a `ConfigMap`.
        keys: Option<BTreeSet<String>>,
    },
}

#[derive(Default)]
pub(super) struct Lookups(BTreeMap<Key, Lookup>);

impl Lookups {
    pub(super) async fn read(reader: &Reader, keys: BTreeSet<Key>) -> Result<Self, AppError> {
        let (mut found, mut reads) = (BTreeMap::new(), Vec::new());
        for (index, key) in keys.into_iter().enumerate() {
            if index < MAX_LOOKUPS {
                reads.push(look_up(reader, key));
            } else {
                let message = format!("{} was not looked up: there are too many.", key.title());
                found.insert(
                    key,
                    Lookup::Unread(DefinitionPartial {
                        kind: DefinitionPartialKind::Truncated,
                        message,
                        object: None,
                    }),
                );
            }
        }
        for read in bounded_join_all(reads, CONCURRENT_LOOKUPS).await {
            let (key, lookup) = read?;
            found.insert(key, lookup);
        }
        Ok(Self(found))
    }

    pub(super) fn get(&self, key: &Key) -> Option<&Lookup> {
        self.0.get(key)
    }
}

async fn look_up(reader: &Reader, key: Key) -> Result<(Key, Lookup), AppError> {
    // No object can have such a name, and it must not become part of a request path.
    if validate_path_segment(&key.name, "resource name").is_err()
        || validate_path_segment(&key.namespace, "namespace").is_err()
    {
        return Ok((key, Lookup::Missing));
    }
    let client = reader.client.clone();
    let read = match key.kind.as_str() {
        "Secret" => Api::<Secret>::namespaced(client, &key.namespace)
            .get_metadata_opt(&key.name)
            .await
            .map(|found| found.map(|found| (found.metadata, None))),
        "ServiceAccount" => Api::<ServiceAccount>::namespaced(client, &key.namespace)
            .get_metadata_opt(&key.name)
            .await
            .map(|found| found.map(|found| (found.metadata, None))),
        "ConfigMap" => Api::<ConfigMap>::namespaced(client, &key.namespace)
            .get_opt(&key.name)
            .await
            .map(|found| found.map(|found| (found.metadata.clone(), Some(names(&found))))),
        _ => return Ok((key, Lookup::Missing)),
    };
    let lookup = match read {
        Ok(None) => Lookup::Missing,
        Ok(Some((metadata, keys))) => Lookup::Found {
            version: version(metadata),
            keys,
        },
        Err(error) => Lookup::Unread(unread(error.into(), &key.title(), None)?),
    };
    Ok((key, lookup))
}

fn names(map: &ConfigMap) -> BTreeSet<String> {
    let text = map.data.iter().flat_map(BTreeMap::keys);
    let binary = map.binary_data.iter().flat_map(BTreeMap::keys);
    text.chain(binary).cloned().collect()
}

/// Tells one state of the object from another without its content.
fn version(metadata: ObjectMeta) -> String {
    metadata
        .resource_version
        .unwrap_or_else(|| "unknown version".into())
}
