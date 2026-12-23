//! Lets the readers of one list share its download. The table, map and metrics of
//! a view start together, and each reads every Pod and `ReplicaSet`.
//!
//! Failure modes:
//! 1. Readers that start together still download the list once each, or one gets
//!    the rows as another reader decodes them.
//! 2. A reader that starts after a refresh, a watch event or a closed workspace
//!    joins an older download and shows data from before it.
//! 3. A finished download is reused, or its body stays in memory.
//! 4. Readers of another source, context, client, namespace, selector, limit or
//!    format share a download, so a kubeconfig edit still shows the older cluster.
//! 5. The first reader leaves and the others never finish, or all leave and the
//!    download keeps running.
//! 6. An error loses its kind or text, so a denied list no longer reads as denied.
//!
//! Only a download that still runs is joined, and it lives as long as its readers.
//! [`super::ClusterLiveStore`] detaches running downloads wherever it marks data stale:
//! earlier readers keep theirs and later ones start another.

use super::{
    list_projection::{Dynamic, list_request, read_text},
    parallel_list,
};
use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared, WeakShared},
};
use http::{Request, header::ACCEPT};
use kube::{
    Client,
    api::{Api, DynamicObject, ListParams, ObjectList},
    core::PartialObjectMeta,
};
use serde::de::DeserializeOwned;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

type SharedBody = Result<Arc<String>, Arc<kube::Error>>;
type Download = BoxFuture<'static, SharedBody>;

/// The list downloads of one live store that still run.
#[derive(Default)]
pub struct ListReads {
    downloads: Mutex<HashMap<String, WeakShared<Download>>>,
}

impl ListReads {
    fn join_or_start(&self, key: String, start: impl FnOnce() -> Download) -> Shared<Download> {
        let mut downloads = self.downloads.lock().expect("list downloads lock");
        if let Some(joined) = downloads.get(&key).and_then(still_running) {
            return joined;
        }

        downloads.retain(|_, download| still_running(download).is_some());

        let started = start().shared();
        // Only a finished download has no handle, and nothing has polled this one.
        if let Some(handle) = started.downgrade() {
            downloads.insert(key, handle);
        }

        started
    }

    /// Keeps later readers of the lists under `key_prefix` from joining a
    /// download that runs now.
    pub(super) fn detach(&self, key_prefix: &str) {
        self.downloads
            .lock()
            .expect("list downloads lock")
            .retain(|key, _| !key.starts_with(key_prefix));
    }

    pub(super) fn detach_all(&self) {
        self.downloads.lock().expect("list downloads lock").clear();
    }

    #[cfg(all(test, feature = "test-support"))]
    pub(super) fn running(&self) -> usize {
        let downloads = self.downloads.lock().unwrap();
        downloads.values().filter_map(still_running).count()
    }
}

fn still_running(download: &WeakShared<Download>) -> Option<Shared<Download>> {
    download
        .upgrade()
        .filter(|download| download.peek().is_none())
}

/// A client whose lists share their download with other readers of the same list,
/// when it comes from an access that shares. One made from a [`Client`] does not.
#[derive(Clone)]
pub struct ListClient {
    client: Client,
    sharing: Option<Sharing>,
}

#[derive(Clone)]
struct Sharing {
    reads: Arc<ListReads>,
    key_prefix: Arc<str>,
}

impl Sharing {
    fn download_key(&self, request: &Request<Vec<u8>>) -> String {
        // Whole objects and their metadata alone have the same URI.
        let accepted_format = request
            .headers()
            .get(ACCEPT)
            .map_or("", |accept| accept.to_str().unwrap_or_default());

        format!("{}{accepted_format}|{}", self.key_prefix, request.uri())
    }
}

impl From<Client> for ListClient {
    fn from(client: Client) -> Self {
        Self {
            client,
            sharing: None,
        }
    }
}

/// A downloaded list.
pub struct ListBody(Arc<String>);

impl ListBody {
    /// The list, with each item decoded as `P`.
    pub fn decode<P>(&self) -> Result<ObjectList<P>, Arc<kube::Error>>
    where
        P: DeserializeOwned + Clone + Send,
    {
        parallel_list::decode(&self.0).map_err(|error| Arc::new(kube::Error::SerdeError(error)))
    }
}

impl ListClient {
    /// `key_prefix` names everything but the request that decides what a list answers.
    pub(super) fn sharing(client: Client, reads: Arc<ListReads>, key_prefix: String) -> Self {
        Self {
            client,
            sharing: Some(Sharing {
                reads,
                key_prefix: key_prefix.into(),
            }),
        }
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    /// Lists `api`, with each item decoded as `P`.
    pub async fn list<K, P>(
        &self,
        api: &Api<K>,
        params: &ListParams,
    ) -> Result<ObjectList<P>, Arc<kube::Error>>
    where
        K: kube::Resource,
        P: DeserializeOwned + Clone + Send,
    {
        let body = self.body(list_request(api, params)?).await?;

        parallel_list::decode(&body).map_err(|error| Arc::new(kube::Error::SerdeError(error)))
    }

    /// The body `list` decodes, for a caller that picks the item type while it loads.
    pub async fn list_body<K: kube::Resource>(
        &self,
        api: &Api<K>,
        params: &ListParams,
    ) -> Result<ListBody, Arc<kube::Error>> {
        self.body(list_request(api, params)?).await.map(ListBody)
    }

    /// `Api::list`, with a large body decoded on several threads.
    pub async fn list_objects<K>(
        &self,
        api: &Api<K>,
        params: &ListParams,
    ) -> Result<ObjectList<K>, Arc<kube::Error>>
    where
        K: kube::Resource + DeserializeOwned + Clone + Send,
    {
        let body = self.body(list_request(api, params)?).await?;

        decode_logged(&body)
    }

    /// `Api::list_metadata`, with a large body decoded on several threads.
    pub async fn list_metadata<K>(
        &self,
        api: &Api<K>,
        params: &ListParams,
    ) -> Result<ObjectList<PartialObjectMeta<K>>, Arc<kube::Error>>
    where
        K: kube::Resource,
        PartialObjectMeta<K>: DeserializeOwned + Clone + Send,
    {
        let mut request = kube::core::Request::new(api.resource_url())
            .list_metadata(params)
            .map_err(kube::Error::BuildRequest)?;
        request.extensions_mut().insert("list_metadata");
        let body = self.body(request).await?;

        decode_logged(&body)
    }

    pub async fn list_dynamic(
        &self,
        api: &Api<DynamicObject>,
        params: &ListParams,
    ) -> Result<ObjectList<DynamicObject>, Arc<kube::Error>> {
        let objects: ObjectList<Dynamic> = self.list(api, params).await?;

        Ok(ObjectList {
            types: objects.types,
            metadata: objects.metadata,
            items: objects.items.into_iter().map(Into::into).collect(),
        })
    }

    async fn body(&self, request: Request<Vec<u8>>) -> SharedBody {
        let Some(sharing) = &self.sharing else {
            return download(self.client.clone(), request).await;
        };

        let key = sharing.download_key(&request);
        let client = self.client.clone();
        sharing
            .reads
            .join_or_start(key, || download(client, request).boxed())
            .await
    }
}

async fn download(client: Client, request: Request<Vec<u8>>) -> SharedBody {
    Ok(Arc::new(read_text(client, request).await?))
}

fn decode_logged<P>(text: &str) -> Result<ObjectList<P>, Arc<kube::Error>>
where
    P: DeserializeOwned + Clone + Send,
{
    parallel_list::decode(text).map_err(|error| {
        // As `Client::request` logs it.
        tracing::warn!(target: "kube_client::client", "{}, {:?}", text, error);
        Arc::new(kube::Error::SerdeError(error))
    })
}

#[cfg(all(test, feature = "test-support"))]
#[path = "shared_list_tests.rs"]
mod tests;
