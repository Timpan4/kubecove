//! Bounded lists of one context that keep what is missing beside what was read.

use crate::commands::helpers::extract_git_ops_owner;
use crate::models::{
    AppError, AppErrorKind, DeliveryObjectRef, FleetArea, FleetCoverage, FleetCoverageState,
    FleetGap, FleetGapReason, FleetOwner,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::{
    Client,
    api::{Api, ApiResource, DynamicObject, ListParams, ObjectList},
};
use kubecove_kube::commands::list_projection::{self, bounded_join_all};
use serde::de::DeserializeOwned;

const PAGE: u32 = 500;
const MAX_NAMESPACE_READS: usize = 8;
const HELM_RELEASE: &str = "meta.helm.sh/release-name";
const HELM_NAMESPACE: &str = "meta.helm.sh/release-namespace";

/// One kind to list.
#[derive(Clone, Debug)]
pub(super) struct Kind {
    pub resource: ApiResource,
    pub namespaced: bool,
}

impl Kind {
    pub fn new(group: &str, version: &str, kind: &str, plural: &str, namespaced: bool) -> Self {
        let api_version = if group.is_empty() {
            version.to_owned()
        } else {
            format!("{group}/{version}")
        };
        Self {
            resource: ApiResource {
                group: group.to_owned(),
                version: version.to_owned(),
                api_version,
                kind: kind.to_owned(),
                plural: plural.to_owned(),
            },
            namespaced,
        }
    }

    fn permission(&self) -> String {
        let ApiResource { group, plural, .. } = &self.resource;
        if group.is_empty() {
            format!("list {plural}")
        } else {
            format!("list {plural}.{group}")
        }
    }
}

/// How to ask for the objects of a list.
#[derive(Clone, Copy)]
pub(super) enum Format {
    Object,
    /// `PartialObjectMetadata`, which leaves spec, status and data on the server.
    Metadata,
}

pub(super) struct Query<'a> {
    pub area: FleetArea,
    pub kind: &'a Kind,
    pub format: Format,
    pub params: ListParams,
    /// Objects read before the list counts as cut off.
    pub max: usize,
    /// Whether to read the workspace namespaces when the whole context is denied.
    pub by_namespace: bool,
}

/// The objects of one kind that were read, and what is missing.
pub(super) struct Listing<P> {
    pub items: Vec<P>,
    pub gaps: Vec<FleetGap>,
    /// At least one list answered with objects.
    read: bool,
    /// The API server does not serve the kind.
    missing: bool,
}

impl<P> Listing<P> {
    fn empty() -> Self {
        Self {
            items: Vec::new(),
            gaps: Vec::new(),
            read: false,
            missing: false,
        }
    }

    pub fn state(&self) -> FleetCoverageState {
        match (self.missing, self.gaps.is_empty(), self.read) {
            (true, ..) => FleetCoverageState::NotInstalled,
            (_, true, _) => FleetCoverageState::Complete,
            (_, false, true) => FleetCoverageState::Partial,
            (_, false, false) => FleetCoverageState::Unavailable,
        }
    }

    pub fn complete(&self) -> bool {
        self.state() == FleetCoverageState::Complete
    }
}

/// The coverage of an area that reads several lists.
pub(super) fn coverage(area: FleetArea, lists: &[(FleetCoverageState, usize)]) -> FleetCoverage {
    use FleetCoverageState::{Complete, NotInstalled, Partial, Unavailable};
    let has = |state| lists.iter().any(|(own, _)| *own == state);
    let state = if has(Partial) || (has(Unavailable) && has(Complete)) {
        Partial
    } else if has(Unavailable) {
        Unavailable
    } else if has(Complete) {
        Complete
    } else {
        NotInstalled
    };
    let known = lists.iter().map(|(_, known)| known).sum();
    FleetCoverage {
        area,
        state,
        known: matches!(state, Complete | Partial).then_some(known),
    }
}

/// Cancellation and an expired sign-in end the report. They say nothing about one read.
pub(super) fn is_fatal(error: &AppError) -> bool {
    matches!(
        error.kind,
        AppErrorKind::Cancelled | AppErrorKind::CredentialUnavailable
    )
}

/// `scope` is appended to the sentence, such as ` in payments`. Server text stays out, because
/// it can quote other data.
pub(super) fn gap(
    area: FleetArea,
    permission: String,
    namespace: Option<&str>,
    scope: &str,
    error: &AppError,
) -> FleetGap {
    let (reason, message) = match error.kind {
        AppErrorKind::Forbidden => (
            FleetGapReason::Denied,
            format!("Kubernetes denied {permission}{scope}."),
        ),
        AppErrorKind::Network | AppErrorKind::Transport => (
            FleetGapReason::Unreachable,
            format!("The API server did not answer {permission}{scope}."),
        ),
        AppErrorKind::Serialization => (
            FleetGapReason::Unreadable,
            format!("The answer to {permission}{scope} could not be read."),
        ),
        _ => (
            FleetGapReason::Failed,
            format!("Kubernetes could not answer {permission}{scope}."),
        ),
    };
    FleetGap {
        area,
        permission,
        namespace: namespace.map(str::to_owned),
        reason,
        message,
    }
}

/// Where a list of `kind` looked, for a sentence.
fn scope(kind: &Kind, namespace: Option<&str>) -> String {
    match namespace {
        Some(namespace) => format!(" in {namespace}"),
        None if kind.namespaced => " in all namespaces".into(),
        None => String::new(),
    }
}

pub(super) struct Reader {
    pub client: Client,
    pub cluster: String,
    namespaces: Vec<String>,
}

impl Reader {
    pub fn new(client: Client, cluster: String, mut namespaces: Vec<String>) -> Self {
        namespaces.sort_unstable();
        namespaces.dedup();
        Self {
            client,
            cluster,
            namespaces,
        }
    }

    pub fn object(&self, kind: &Kind, metadata: &ObjectMeta) -> DeliveryObjectRef {
        DeliveryObjectRef {
            cluster: self.cluster.clone(),
            api_version: Some(kind.resource.api_version.clone()),
            kind: kind.resource.kind.clone(),
            namespace: metadata.namespace.clone(),
            name: metadata.name.clone().unwrap_or_default(),
            uid: metadata.uid.clone(),
        }
    }

    /// Lists the whole context, or the workspace namespaces when that is denied. Only an error
    /// that ends the report is an error here.
    pub async fn list<P>(&self, query: Query<'_>) -> Result<Listing<P>, AppError>
    where
        P: DeserializeOwned + Clone + Send,
    {
        let mut listing = Listing::empty();
        match self.pages::<P>(&query, None).await {
            Ok(page) => listing.add(page, &query, None),
            Err(error) if is_fatal(&error) => return Err(error),
            Err(error) if error.kind == AppErrorKind::NotFound => listing.missing = true,
            Err(error) => {
                listing.refuse(&error, &query, None);
                if error.kind == AppErrorKind::Forbidden
                    && query.by_namespace
                    && query.kind.namespaced
                {
                    let reads: Vec<_> = self
                        .namespaces
                        .iter()
                        .map(|namespace| self.pages::<P>(&query, Some(namespace)))
                        .collect();
                    let answers = bounded_join_all(reads, MAX_NAMESPACE_READS).await;
                    for (namespace, answer) in self.namespaces.iter().zip(answers) {
                        match answer {
                            Ok(page) => listing.add(page, &query, Some(namespace)),
                            Err(error) if is_fatal(&error) => return Err(error),
                            Err(error) => listing.refuse(&error, &query, Some(namespace)),
                        }
                    }
                }
            }
        }
        Ok(listing)
    }

    /// Every page up to `max`, and whether that is all of them.
    async fn pages<P>(
        &self,
        query: &Query<'_>,
        namespace: Option<&str>,
    ) -> Result<(Vec<P>, bool), AppError>
    where
        P: DeserializeOwned + Clone + Send,
    {
        let resource = &query.kind.resource;
        let api: Api<DynamicObject> = match namespace {
            Some(namespace) => Api::namespaced_with(self.client.clone(), namespace, resource),
            None => Api::all_with(self.client.clone(), resource),
        };
        let mut params = query.params.clone().limit(PAGE);
        let mut items = Vec::new();
        loop {
            let page = page::<P>(&api, &params, query.format).await?;
            items.extend(page.items);
            let next = page.metadata.continue_.filter(|token| !token.is_empty());
            if next.is_none() || items.len() >= query.max {
                let complete = next.is_none() && items.len() <= query.max;
                items.truncate(query.max);
                return Ok((items, complete));
            }
            params.continue_token = next;
        }
    }
}

async fn page<P>(
    api: &Api<DynamicObject>,
    params: &ListParams,
    format: Format,
) -> Result<ObjectList<P>, kube::Error>
where
    P: DeserializeOwned + Clone + Send,
{
    match format {
        Format::Object => list_projection::list(api.clone(), params).await,
        Format::Metadata => {
            let mut request = kube::core::Request::new(api.resource_url())
                .list_metadata(params)
                .map_err(kube::Error::BuildRequest)?;
            request.extensions_mut().insert("list_metadata");
            let text = api.clone().into_client().request_text(request).await?;
            serde_json::from_str(&text).map_err(kube::Error::SerdeError)
        }
    }
}

impl<P> Listing<P> {
    fn add(
        &mut self,
        (items, complete): (Vec<P>, bool),
        query: &Query<'_>,
        namespace: Option<&str>,
    ) {
        self.read = true;
        self.items.extend(items);
        if !complete {
            let permission = query.kind.permission();
            let scope = scope(query.kind, namespace);
            self.gaps.push(FleetGap {
                area: query.area,
                namespace: namespace.map(str::to_owned),
                reason: FleetGapReason::Truncated,
                message: format!(
                    "More than {} objects exist, so {permission}{scope} is incomplete.",
                    query.max
                ),
                permission,
            });
        }
    }

    fn refuse(&mut self, error: &AppError, query: &Query<'_>, namespace: Option<&str>) {
        self.gaps.push(gap(
            query.area,
            query.kind.permission(),
            namespace,
            &scope(query.kind, namespace),
            error,
        ));
    }
}

/// Who manages an object. `GitOps` wins over Helm, because a controller can render a chart.
pub(super) fn owner(metadata: &ObjectMeta) -> Option<FleetOwner> {
    if let Some(owner) = extract_git_ops_owner(metadata) {
        return Some(FleetOwner {
            kind: owner.kind,
            namespace: owner.namespace,
            name: owner.name,
        });
    }
    let annotations = metadata.annotations.as_ref()?;
    let name = annotations
        .get(HELM_RELEASE)
        .filter(|name| !name.is_empty())?;
    Some(FleetOwner {
        kind: "Helm release".into(),
        namespace: annotations.get(HELM_NAMESPACE).cloned(),
        name: name.clone(),
    })
}
