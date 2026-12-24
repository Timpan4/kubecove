use crate::commands::helpers::FluxOwnershipIndex;
use crate::models::ResourceSummary;
use serde::{Serialize, Serializer};
use std::{cmp::Ordering, sync::Arc};

fn identity_parts(row: &ResourceSummary) -> [&str; 6] {
    [
        row.cluster.as_str(),
        row.kind.as_str(),
        row.api_version.as_deref().unwrap_or(""),
        row.plural.as_deref().unwrap_or(""),
        row.namespace.as_deref().unwrap_or(""),
        row.name.as_str(),
    ]
}

fn delimited_bytes<'a>(parts: &'a [&str]) -> impl Iterator<Item = u8> + 'a {
    parts
        .iter()
        .enumerate()
        .flat_map(|(index, part)| (index != 0).then_some(b':').into_iter().chain(part.bytes()))
}

fn compare_identity(left: &ResourceSummary, right: &ResourceSummary) -> Ordering {
    let left = identity_parts(left);
    let right = identity_parts(right);
    for (index, (&a, &b)) in left.iter().zip(&right).enumerate() {
        if a == b {
            continue;
        }
        if index + 1 == left.len() {
            return a.cmp(b);
        }
        if let Some(rest) = a.as_bytes().strip_prefix(b.as_bytes()) {
            let next = rest[0];
            if next != b':' {
                return next.cmp(&b':');
            }
            return delimited_bytes(&left[index..]).cmp(delimited_bytes(&right[index..]));
        }
        if let Some(rest) = b.as_bytes().strip_prefix(a.as_bytes()) {
            let next = rest[0];
            if next != b':' {
                return b':'.cmp(&next);
            }
            return delimited_bytes(&left[index..]).cmp(delimited_bytes(&right[index..]));
        }
        return a.cmp(b);
    }
    Ordering::Equal
}

enum RowRef {
    Cached(CachedPosition),
    Changed(u32),
}

/// Ordered as the rows of the batches follow each other.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct CachedPosition {
    batch: u32,
    row: u32,
}

impl CachedPosition {
    fn row_in(self, batches: &[Arc<Vec<ResourceSummary>>]) -> &ResourceSummary {
        // Both fields come from `compact_index`, so they fit a `usize` again.
        &batches[self.batch as usize][self.row as usize]
    }
}

/// Smaller than a `usize`, since a scope keeps one reference per row.
fn compact_index(index: usize) -> u32 {
    u32::try_from(index).expect("a scope holds fewer than 2^32 rows")
}

#[derive(Default)]
pub struct SharedRows {
    batches: Vec<Arc<Vec<ResourceSummary>>>,
    rows: Vec<RowRef>,
    changed: Vec<ResourceSummary>,
}

impl SharedRows {
    pub(super) fn new(
        batches: Vec<Arc<Vec<ResourceSummary>>>,
        index: &FluxOwnershipIndex,
        namespaces: &[String],
    ) -> Self {
        let mut unique = Vec::with_capacity(batches.iter().map(|batch| batch.len()).sum());
        for (batch_index, batch) in batches.iter().enumerate() {
            for (row_index, row) in batch.iter().enumerate() {
                let position = CachedPosition {
                    batch: compact_index(batch_index),
                    row: compact_index(row_index),
                };
                unique.push((row, position));
            }
        }

        // For equal keys, put the last row first so deduplication retains it.
        // Lists arrive almost in this order, and the stable sort merges sorted runs.
        unique.sort_by(|(left, left_position), (right, right_position)| {
            compare_identity(left, right).then_with(|| right_position.cmp(left_position))
        });
        unique.dedup_by(|(later, _), (kept, _)| compare_identity(later, kept).is_eq());

        let mut rows = Vec::with_capacity(unique.len());
        // A partial index marks every row.
        let mut changed = Vec::with_capacity(if index.partial { unique.len() } else { 0 });
        for (summary, position) in unique {
            if let Some(summary) = index.enriched_summary(summary, namespaces) {
                rows.push(RowRef::Changed(compact_index(changed.len())));
                changed.push(summary);
            } else {
                rows.push(RowRef::Cached(position));
            }
        }
        Self {
            batches,
            rows,
            changed,
        }
    }

    pub(super) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn iter(&self) -> impl ExactSizeIterator<Item = &ResourceSummary> {
        self.rows.iter().map(|row| self.get(row))
    }

    fn get(&self, row: &RowRef) -> &ResourceSummary {
        match *row {
            RowRef::Cached(position) => position.row_in(&self.batches),
            // Made by `compact_index`, so it fits a `usize` again.
            RowRef::Changed(index) => &self.changed[index as usize],
        }
    }

    pub(super) fn into_resources(self) -> Vec<ResourceSummary> {
        let Self {
            batches,
            rows,
            changed,
        } = self;
        let mut changed = changed.into_iter();
        rows.into_iter()
            .map(|row| match row {
                RowRef::Cached(position) => position.row_in(&batches).clone(),
                // Changed rows are appended in the same order as their references.
                RowRef::Changed(_) => changed.next().expect("changed scope row"),
            })
            .collect()
    }
}

impl Serialize for SharedRows {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shared_rows_preserve_owned_assembly_bytes_and_only_copy_changed_rows() {
        // Failure modes: reordered rows, first/last duplicate precedence, lost
        // partial ownership flags, or copying unchanged cached rows.
        let first:ResourceSummary = serde_json::from_value(json!({"kind":"Pod", "cluster":"context", "name":"app", "namespace":"tenant", "age":"1m", "status":"Running", "restarts":2})).unwrap();
        let mut replacement = first.clone();
        replacement.status = Some("Pending".into());
        let mut other = first.clone();
        other.name = "another".into();
        let batches = vec![Arc::new(vec![first, other]), Arc::new(vec![replacement])];
        for partial in [false, true] {
            let mut index = FluxOwnershipIndex::default();
            index.partial = partial;
            let expected = super::super::assemble_post_fetch_scope(
                batches
                    .iter()
                    .flat_map(|batch| batch.iter().cloned())
                    .collect(),
                index.clone(),
                &[],
            );
            let shared = SharedRows::new(batches.clone(), &index, &[]);
            assert_eq!(
                serde_json::to_vec(&shared).unwrap(),
                serde_json::to_vec(&expected).unwrap()
            );
            assert_eq!(
                shared.changed.len(),
                if partial { expected.len() } else { 0 }
            );
            let response = super::super::ResourceScopeResponse {
                resources: shared,
                completed_requests: Vec::new(),
                resource_versions: Vec::new(),
                failures: Vec::new(),
            };
            let expected_response = crate::models::ResourceScopeResult {
                resources: expected,
                completed_requests: Vec::new(),
                resource_versions: Vec::new(),
                failures: Vec::new(),
            };
            assert_eq!(
                serde_json::to_vec(&response).unwrap(),
                serde_json::to_vec(&expected_response).unwrap()
            );
            assert_eq!(
                serde_json::to_vec(&response.resources.into_resources()).unwrap(),
                serde_json::to_vec(&expected_response.resources).unwrap()
            );
        }
        assert!(!batches[0][0].git_ops_ownership_partial);
    }

    #[test]
    fn shared_rows_keep_delimited_identity_order_and_last_duplicate() {
        let rows: Vec<ResourceSummary> = serde_json::from_value(json!([
            {"cluster": "a", "kind": "Pod", "name": "base", "age": "1m"},
            {"cluster": "a-b", "kind": "Pod", "name": "dash", "age": "1m"},
            {"cluster": "a0", "kind": "Pod", "name": "digit", "age": "1m"},
            {"cluster": "a:custom", "kind": "Pod", "name": "duplicate", "age": "1m"},
            {"cluster": "a", "kind": "custom:Pod", "name": "duplicate", "age": "2m"}
        ]))
        .unwrap();
        let shared = SharedRows::new(vec![Arc::new(rows)], &FluxOwnershipIndex::default(), &[]);
        assert_eq!(
            shared
                .iter()
                .map(|row| (row.name.as_str(), row.age.as_str()))
                .collect::<Vec<_>>(),
            [
                ("dash", "1m"),
                ("digit", "1m"),
                ("base", "1m"),
                ("duplicate", "2m")
            ],
        );
    }

    #[tokio::test]
    async fn shared_rows_match_owned_assembly_with_scoped_flux_inventory() {
        use crate::commands::helpers::fetch_flux_ownership_index;
        use http::{Request, Response};
        use kube::client::Body;

        let (service, mut handle) = tower_test::mock::pair::<Request<Body>, Response<Body>>();
        let read = fetch_flux_ownership_index(kube::Client::new(service, "default"));
        let respond = async move {
            for _ in 0..2 {
                let (request, send) = handle.next_request().await.unwrap();
                let mut list = json!({"apiVersion": "v1", "kind": "List", "items": []});
                if request.uri().path().ends_with("/kustomizations") {
                    list["items"] = json!([{
                        "apiVersion": "kustomize.toolkit.fluxcd.io/v1",
                        "kind": "Kustomization",
                        "metadata": {"name": "apps", "namespace": "flux-system"},
                        "status": {"inventory": {"entries": [
                            {"id": "tenant_app_apps_Deployment", "v": "v1"},
                            {"id": "other_app_apps_Deployment", "v": "v1"},
                            {"id": "_shared_storage.k8s.io_StorageClass", "v": "v1"}
                        ]}}
                    }]);
                }
                send.send_response(Response::new(Body::from(
                    serde_json::to_vec(&list).unwrap(),
                )));
            }
        };
        let (index, ()) = tokio::join!(read, respond);
        let index = index.unwrap();
        assert_eq!(index.retained_item_count(), 3);

        let rows: Vec<ResourceSummary> = serde_json::from_value(json!([
            {"kind": "Deployment", "apiVersion": "apps/v1", "cluster": "test",
             "name": "app", "namespace": "tenant", "age": "1m"},
            {"kind": "Deployment", "apiVersion": "apps/v1", "cluster": "test",
             "name": "app", "namespace": "other", "age": "1m"},
            {"kind": "StorageClass", "apiVersion": "storage.k8s.io/v1", "cluster": "test",
             "name": "shared", "age": "1m"}
        ]))
        .unwrap();
        let namespaces = ["tenant".to_string()];
        let expected =
            super::super::assemble_post_fetch_scope(rows.clone(), index.clone(), &namespaces);
        let shared = SharedRows::new(vec![Arc::new(rows)], &index, &namespaces);
        assert_eq!(
            serde_json::to_vec(&shared).unwrap(),
            serde_json::to_vec(&expected).unwrap()
        );
        assert_eq!(shared.changed.len(), 2);
        for row in shared.into_resources() {
            let owner_namespace = row
                .git_ops_owner
                .as_ref()
                .and_then(|owner| owner.namespace.as_deref());
            let expected_namespace =
                (row.namespace.as_deref() != Some("other")).then_some("flux-system");
            assert_eq!(owner_namespace, expected_namespace, "{}", row.name);
        }
    }
}
