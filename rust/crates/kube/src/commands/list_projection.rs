//! Internal list decoders. Detail/get paths continue to decode complete objects.
use crate::commands::{helpers::is_ownership_key, parallel_list};
use futures_util::io::AsyncReadExt;
use http::Request;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ObjectMeta, OwnerReference, Time};
use kube::Client;
use kube::api::{Api, DynamicObject, ListParams, ObjectList, TypeMeta};
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use std::{borrow::Cow, collections::BTreeMap, future::Future, marker::PhantomData};

/// Bound list fetches without delaying new work behind an earlier slow result.
/// All fetches finish before callers inspect errors; dropping this future cancels
/// its children without spawning detached work.
pub async fn bounded_join_all<I>(futures: I, limit: usize) -> Vec<<I::Item as Future>::Output>
where
    I: IntoIterator,
    I::Item: Future,
{
    let permits = tokio::sync::Semaphore::new(limit);
    futures_util::future::join_all(futures.into_iter().map(|future| {
        let permits = &permits;
        async move {
            let _permit = permits.acquire().await.expect("list semaphore stays open");
            future.await
        }
    }))
    .await
}

pub async fn list<K: kube::Resource, P: DeserializeOwned + Clone + Send>(
    api: Api<K>,
    params: &ListParams,
) -> Result<ObjectList<P>, kube::Error> {
    let request = list_request(&api, params)?;
    let text = read_text(api.into_client(), request).await?;

    parallel_list::decode(&text).map_err(kube::Error::SerdeError)
}

pub(super) fn list_request<K: kube::Resource>(
    api: &Api<K>,
    params: &ListParams,
) -> Result<Request<Vec<u8>>, kube::Error> {
    let mut request = kube::core::Request::new(api.resource_url())
        .list(params)
        .map_err(kube::Error::BuildRequest)?;
    request.extensions_mut().insert("list");

    Ok(request)
}

pub(super) async fn read_text(
    client: Client,
    request: Request<Vec<u8>>,
) -> Result<String, kube::Error> {
    let stream = client.request_stream(request).await?;
    futures_util::pin_mut!(stream);

    let mut bytes = Vec::new();
    stream
        .read_to_end(&mut bytes)
        .await
        .map_err(|error| kube::Error::Service(Box::new(error)))?;

    String::from_utf8(bytes).map_err(kube::Error::FromUtf8)
}

/// Text borrowed from the decoded document unless it holds escapes, for values
/// that are compared or dropped.
#[derive(Default, Deserialize)]
#[serde(transparent)]
pub struct Text<'a>(#[serde(borrow)] pub Cow<'a, str>);

pub(super) const LAST_APPLIED: &str = "kubectl.kubernetes.io/last-applied-configuration";

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata<L, A> {
    name: Option<String>,
    namespace: Option<String>,
    uid: Option<String>,
    creation_timestamp: Option<Time>,
    deletion_timestamp: Option<Time>,
    generation: Option<i64>,
    labels: Option<L>,
    annotations: Option<A>,
    owner_references: Option<Vec<OwnerReference>>,
}

#[derive(Default)]
struct Annotations(BTreeMap<String, String>);

impl From<Annotations> for BTreeMap<String, String> {
    fn from(annotations: Annotations) -> Self {
        annotations.0
    }
}

impl<'de> Deserialize<'de> for Annotations {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Annotations;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("annotations")
            }
            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                mut map: M,
            ) -> Result<Self::Value, M::Error> {
                let mut annotations = BTreeMap::new();
                while let Some(key) = map.next_key::<String>()? {
                    if key == LAST_APPLIED {
                        map.next_value::<serde::de::IgnoredAny>()?;
                    } else {
                        annotations.insert(key, map.next_value::<String>()?);
                    }
                }
                Ok(Annotations(annotations))
            }
        }
        deserializer.deserialize_map(Visitor)
    }
}

/// The labels, or with `ANNOTATIONS` the annotations, that a row reads. Every
/// entry is still checked to be text, but only ownership evidence is stored.
#[derive(Default)]
struct Ownership<const ANNOTATIONS: bool>(BTreeMap<String, String>);

impl<const ANNOTATIONS: bool> From<Ownership<ANNOTATIONS>> for BTreeMap<String, String> {
    fn from(ownership: Ownership<ANNOTATIONS>) -> Self {
        ownership.0
    }
}

type OwnershipLabels = Ownership<false>;
type OwnershipAnnotations = Ownership<true>;

struct OwnershipVisitor<const ANNOTATIONS: bool>;

impl<'de, const ANNOTATIONS: bool> serde::de::Visitor<'de> for OwnershipVisitor<ANNOTATIONS> {
    type Value = Ownership<ANNOTATIONS>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(if ANNOTATIONS { "annotations" } else { "a map" })
    }

    fn visit_map<M: serde::de::MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
        let mut ownership_entries = BTreeMap::new();
        while let Some(Text(key)) = map.next_key::<Text<'de>>()? {
            if ANNOTATIONS && key.as_ref() == LAST_APPLIED {
                map.next_value::<serde::de::IgnoredAny>()?;
                continue;
            }

            let Text(value) = map.next_value::<Text<'de>>()?;
            if is_ownership_key(&key) {
                ownership_entries.insert(key.into_owned(), value.into_owned());
            }
        }

        Ok(Ownership(ownership_entries))
    }
}

impl<'de, const ANNOTATIONS: bool> Deserialize<'de> for Ownership<ANNOTATIONS> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(OwnershipVisitor::<ANNOTATIONS>)
    }
}

fn object_meta<'de, D, L, A>(deserializer: D) -> Result<ObjectMeta, D::Error>
where
    D: Deserializer<'de>,
    L: Deserialize<'de> + Default + Into<BTreeMap<String, String>>,
    A: Deserialize<'de> + Default + Into<BTreeMap<String, String>>,
{
    let value = Option::<Metadata<L, A>>::deserialize(deserializer)?.unwrap_or_default();
    Ok(ObjectMeta {
        name: value.name,
        namespace: value.namespace,
        uid: value.uid,
        creation_timestamp: value.creation_timestamp,
        deletion_timestamp: value.deletion_timestamp,
        generation: value.generation,
        labels: value.labels.map(Into::into),
        annotations: value.annotations.map(Into::into),
        owner_references: value.owner_references,
        ..ObjectMeta::default()
    })
}

pub fn metadata<'de, D: Deserializer<'de>>(deserializer: D) -> Result<ObjectMeta, D::Error> {
    object_meta::<D, BTreeMap<String, String>, Annotations>(deserializer)
}

/// The metadata a row is built from: [`metadata`] with only the labels and
/// annotations that name an owner.
fn row_metadata<'de, D: Deserializer<'de>>(deserializer: D) -> Result<ObjectMeta, D::Error> {
    object_meta::<D, OwnershipLabels, OwnershipAnnotations>(deserializer)
}

/// What [`row_metadata`] decodes from metadata that is already decoded.
fn row_metadata_of(metadata: &ObjectMeta) -> ObjectMeta {
    fn ownership_entries(entries: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        entries
            .iter()
            .filter(|(key, _)| is_ownership_key(key))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    }

    ObjectMeta {
        name: metadata.name.clone(),
        namespace: metadata.namespace.clone(),
        uid: metadata.uid.clone(),
        creation_timestamp: metadata.creation_timestamp.clone(),
        deletion_timestamp: metadata.deletion_timestamp.clone(),
        generation: metadata.generation,
        labels: metadata.labels.as_ref().map(ownership_entries),
        annotations: metadata.annotations.as_ref().map(ownership_entries),
        owner_references: metadata.owner_references.clone(),
        ..ObjectMeta::default()
    }
}

#[derive(Deserialize)]
struct Fields<S, P> {
    #[serde(default, rename = "apiVersion", deserialize_with = "present_string")]
    api_version: Option<String>,
    #[serde(default, deserialize_with = "present_string")]
    kind: Option<String>,
    #[serde(default, deserialize_with = "row_metadata")]
    metadata: ObjectMeta,
    status: Option<S>,
    spec: Option<P>,
}

fn present_string<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

/// A typed list item reduced to what its row reads. `metadata` holds only the
/// labels and annotations that name an owner.
#[derive(Clone)]
pub struct Typed<K, S, P = serde::de::IgnoredAny> {
    pub metadata: ObjectMeta,
    pub status: Option<S>,
    pub spec: Option<P>,
    resource: PhantomData<K>,
}

impl<'de, K, S, P> Deserialize<'de> for Typed<K, S, P>
where
    K: k8s_openapi::Resource,
    S: Deserialize<'de>,
    P: Deserialize<'de>,
{
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Fields::<S, P>::deserialize(deserializer)?;
        if value
            .api_version
            .as_deref()
            .is_some_and(|version| version != K::API_VERSION)
            || value.kind.as_deref().is_some_and(|kind| kind != K::KIND)
        {
            return Err(serde::de::Error::custom("invalid resource type metadata"));
        }
        Ok(Self {
            metadata: value.metadata,
            status: value.status,
            spec: value.spec,
            resource: PhantomData,
        })
    }
}

impl<K, S, P> Typed<K, S, P>
where
    K: k8s_openapi::Resource,
    S: DeserializeOwned,
    P: DeserializeOwned,
{
    /// Decodes a watched object as its list item decodes, or `None` when it
    /// does not decode.
    pub fn from_watched(object: &DynamicObject) -> Option<Self> {
        let Some(data) = plain_data(object) else {
            return serde_json::from_value(serde_json::to_value(object).ok()?).ok();
        };

        let has_expected_type = object
            .types
            .as_ref()
            .is_none_or(|types| types.api_version == K::API_VERSION && types.kind == K::KIND);
        if !has_expected_type {
            return None;
        }

        Some(Self {
            metadata: row_metadata_of(&object.metadata),
            status: watched_field(data, "status").ok()?,
            spec: watched_field(data, "spec").ok()?,
            resource: PhantomData,
        })
    }
}

/// The object's fields beside its type and metadata, when reading them in place
/// gives what serializing the whole object gives. Serializing drops fractions
/// of a second and lets the fields repeat the type or metadata.
fn plain_data(object: &DynamicObject) -> Option<&serde_json::Map<String, serde_json::Value>> {
    let data = object.data.as_object()?;

    let timestamps = [
        &object.metadata.creation_timestamp,
        &object.metadata.deletion_timestamp,
    ];
    let timestamps_keep_their_value = timestamps.into_iter().flatten().all(is_whole_second);
    let repeats_type_or_metadata = ["apiVersion", "kind", "metadata"]
        .iter()
        .any(|key| data.contains_key(*key));

    (timestamps_keep_their_value && !repeats_type_or_metadata).then_some(data)
}

/// Times before 1970 do not count, so their objects are serialized.
fn is_whole_second(time: &Time) -> bool {
    time.0.as_second() >= 0 && time.0.subsec_nanosecond() == 0
}

fn watched_field<T: DeserializeOwned>(
    data: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<Option<T>, serde_json::Error> {
    data.get(key).map_or(Ok(None), Option::<T>::deserialize)
}

/// Whether a custom resource's `spec` has `suspend: true`. The rest of it is skipped, whatever
/// shape it has.
#[derive(Clone, Copy, Default)]
struct Suspend(bool);

impl<'de> Deserialize<'de> for Suspend {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Suspend;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a spec")
            }
            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                mut map: M,
            ) -> Result<Suspend, M::Error> {
                let mut suspend = Suspend::default();
                while let Some(key) = map.next_key::<Text<'de>>()? {
                    if key.0 == "suspend" {
                        suspend.0 = map.next_value::<serde_json::Value>()? == true;
                    } else {
                        map.next_value::<serde::de::IgnoredAny>()?;
                    }
                }
                Ok(suspend)
            }
            fn visit_seq<S: serde::de::SeqAccess<'de>>(
                self,
                mut items: S,
            ) -> Result<Suspend, S::Error> {
                while items.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(Suspend::default())
            }
            fn visit_unit<E>(self) -> Result<Suspend, E> {
                Ok(Suspend::default())
            }
            fn visit_bool<E>(self, _: bool) -> Result<Suspend, E> {
                Ok(Suspend::default())
            }
            fn visit_i64<E>(self, _: i64) -> Result<Suspend, E> {
                Ok(Suspend::default())
            }
            fn visit_u64<E>(self, _: u64) -> Result<Suspend, E> {
                Ok(Suspend::default())
            }
            fn visit_f64<E>(self, _: f64) -> Result<Suspend, E> {
                Ok(Suspend::default())
            }
            fn visit_str<E>(self, _: &str) -> Result<Suspend, E> {
                Ok(Suspend::default())
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

/// A custom resource reduced to what its row reads: `status`, whether its `spec` suspends it, and
/// metadata with only the labels and annotations that name an owner.
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DynamicRow {
    api_version: Option<String>,
    kind: Option<String>,
    #[serde(default, deserialize_with = "row_metadata")]
    metadata: ObjectMeta,
    #[serde(default)]
    spec: Suspend,
    #[serde(default, deserialize_with = "present_value")]
    status: Option<serde_json::Value>,
}

impl From<DynamicRow> for DynamicObject {
    fn from(row: DynamicRow) -> Self {
        Dynamic {
            api_version: row.api_version,
            kind: row.kind,
            metadata: row.metadata,
            spec: row.spec,
            status: row.status,
        }
        .into()
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dynamic {
    api_version: Option<String>,
    kind: Option<String>,
    #[serde(default, deserialize_with = "metadata")]
    metadata: ObjectMeta,
    #[serde(default)]
    spec: Suspend,
    #[serde(default, deserialize_with = "present_value")]
    status: Option<serde_json::Value>,
}

fn present_value<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<serde_json::Value>, D::Error> {
    serde_json::Value::deserialize(deserializer).map(Some)
}

impl From<Dynamic> for DynamicObject {
    fn from(value: Dynamic) -> Self {
        let mut data = serde_json::Map::new();
        if value.spec.0 {
            data.insert("spec".into(), serde_json::json!({ "suspend": true }));
        }
        if let Some(status) = value.status {
            data.insert("status".into(), status);
        }
        Self {
            types: value
                .api_version
                .zip(value.kind)
                .map(|(api_version, kind)| TypeMeta { api_version, kind }),
            metadata: value.metadata,
            data: serde_json::Value::Object(data),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    #[test]
    fn dynamic_status_preserves_missing_null_and_populated_values() {
        for json in [
            r#"{"apiVersion":"example.com/v1","kind":"Widget","metadata":{}}"#,
            r#"{"apiVersion":"example.com/v1","kind":"Widget","metadata":{},"status":null}"#,
            r#"{"apiVersion":"example.com/v1","kind":"Widget","metadata":{},"status":{"ready":true}}"#,
        ] {
            let full: DynamicObject = serde_json::from_str(json).unwrap();
            let projected: DynamicObject = serde_json::from_str::<Dynamic>(json).unwrap().into();
            assert_eq!(projected.data, full.data);
        }
    }

    #[tokio::test]
    async fn bounded_fetches_reuse_slots_and_preserve_order_after_errors() {
        let started = std::cell::Cell::new(0);
        let mut releases = Vec::new();
        let fetches = (0..18)
            .map(|index| {
                let (release, wait) = tokio::sync::oneshot::channel::<()>();
                releases.push(Some(release));
                let started = &started;
                async move {
                    started.set(started.get() + 1);
                    wait.await.unwrap();
                    if index < 2 { Err(index) } else { Ok(index) }
                }
            })
            .collect::<Vec<_>>();
        let joined = bounded_join_all(fetches, 16);
        futures_util::pin_mut!(joined);
        assert!(joined.as_mut().now_or_never().is_none());
        assert_eq!(started.get(), 16);
        // The first fetch stays pending. Finishing the second must admit another.
        releases[1].take().unwrap().send(()).unwrap();
        assert!(joined.as_mut().now_or_never().is_none());
        assert_eq!(started.get(), 17);
        for release in releases.into_iter().flatten() {
            release.send(()).unwrap();
        }
        let results = joined.await;
        assert_eq!(started.get(), 18);
        assert_eq!(
            results,
            (0..18)
                .map(|index| if index < 2 { Err(index) } else { Ok(index) })
                .collect::<Vec<_>>()
        );
        assert_eq!(results.into_iter().collect::<Result<Vec<_>, _>>(), Err(0));
    }
}
