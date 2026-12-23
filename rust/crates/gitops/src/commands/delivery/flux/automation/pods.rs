//! Running Pods, matched to an image by its normalized name.
use crate::commands::delivery::read_gap;
use crate::models::{
    AppError, DeliveryContainer, DeliveryGap, DeliveryGapReason, DeliveryObjectRef, DeliveryPod,
};
use k8s_openapi::api::core::v1::{ContainerStatus, Pod};
use kube::Client;
use kube::api::Api;
use kubecove_kube::commands::helpers::list_params;

const PAGE: u32 = 500;
const MAX_PAGES: usize = 4;

/// An image reference split into its parts, with Docker Hub's short names expanded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Image {
    pub(super) name: String,
    pub(super) tag: Option<String>,
    pub(super) digest: Option<String>,
}

pub(super) fn parse_image(image: &str) -> Image {
    let (rest, digest) = match image.split_once('@') {
        Some((rest, digest)) => (rest, Some(digest.to_string())),
        None => (image, None),
    };
    // A colon before the last slash belongs to the registry's port.
    let (name, tag) = match rest.rsplit_once(':') {
        Some((name, tag)) if !tag.contains('/') => (name, Some(tag.to_string())),
        _ => (rest, None),
    };
    let name = match name.split_once('/') {
        Some(("docker.io" | "index.docker.io", path)) if path.contains('/') => path.to_string(),
        Some(("docker.io" | "index.docker.io", path)) => format!("library/{path}"),
        Some((host, _)) if host.contains(['.', ':']) || host == "localhost" => {
            return Image {
                name: name.to_string(),
                tag,
                digest,
            };
        }
        Some(_) => name.to_string(),
        None => format!("library/{name}"),
    };
    Image {
        name: format!("docker.io/{name}"),
        tag,
        digest,
    }
}

pub(super) struct Container {
    /// What the spec asks for.
    pub(super) image: Image,
    /// What the runtime reports. An in-place update changes the spec first.
    pub(super) running: Option<Image>,
    pub(super) init: bool,
    /// Running, or an init container that finished.
    pub(super) started: bool,
    pub(super) shown: DeliveryContainer,
}

pub(super) struct LivePod {
    object: DeliveryObjectRef,
    ready: bool,
    containers: Vec<Container>,
}

/// The Pods the user can read.
pub(super) struct PodRead {
    pods: Vec<LivePod>,
    /// False when a denied or truncated read leaves Pods out.
    pub(super) complete: bool,
}

impl PodRead {
    pub(super) fn unread() -> Self {
        Self {
            pods: Vec::new(),
            complete: false,
        }
    }

    pub(super) fn containers<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Container> {
        self.pods
            .iter()
            .flat_map(|pod| &pod.containers)
            .filter(move |container| container.image.name == name)
    }

    /// Each Pod that uses the image, and the status fields that report the containers that do.
    pub(super) fn reported(
        &self,
        name: &str,
    ) -> impl Iterator<Item = (&DeliveryObjectRef, Vec<&'static str>)> {
        self.pods.iter().filter_map(move |pod| {
            let fields: Vec<_> = [
                (false, "status.containerStatuses"),
                (true, "status.initContainerStatuses"),
            ]
            .into_iter()
            .filter(|(init, _)| {
                pod.containers
                    .iter()
                    .any(|container| container.init == *init && container.image.name == name)
            })
            .map(|(_, field)| field)
            .collect();
            (!fields.is_empty()).then_some((&pod.object, fields))
        })
    }

    /// The Pods that use the image, with only the containers that do.
    pub(super) fn using(&self, name: &str) -> Vec<DeliveryPod> {
        self.pods
            .iter()
            .filter_map(|pod| {
                let containers: Vec<_> = pod
                    .containers
                    .iter()
                    .filter(|container| container.image.name == name)
                    .map(|container| container.shown.clone())
                    .collect();
                (!containers.is_empty()).then(|| DeliveryPod {
                    object: pod.object.clone(),
                    ready: pod.ready,
                    revision: None,
                    containers,
                })
            })
            .collect()
    }
}

/// Reads Pods in every namespace, or only in `namespace` when the user may not list them all.
pub(super) async fn read(
    client: &Client,
    cluster: &str,
    namespace: &str,
    gaps: &mut Vec<DeliveryGap>,
) -> Result<PodRead, AppError> {
    let everywhere = DeliveryObjectRef {
        cluster: cluster.to_string(),
        api_version: Some("v1".into()),
        kind: "Pod".into(),
        namespace: None,
        name: "*".into(),
        uid: None,
    };
    let gap = |reason, message: String, namespace: Option<&str>| DeliveryGap {
        reason,
        message,
        object: Some(DeliveryObjectRef {
            namespace: namespace.map(str::to_string),
            ..everywhere.clone()
        }),
    };
    match pages(Api::all(client.clone()), cluster).await {
        Ok(read) => {
            let partial = read.partial();
            let complete = partial.is_none();
            gaps.extend(partial.map(|message| gap(DeliveryGapReason::Truncated, message, None)));
            return Ok(PodRead {
                pods: read.pods,
                complete,
            });
        }
        Err(error) => {
            let failed = read_gap(error, everywhere.clone())?;
            if failed.reason != DeliveryGapReason::Denied {
                gaps.push(gap(failed.reason, "Pods could not be listed.".into(), None));
                return Ok(PodRead::unread());
            }
        }
    }
    match pages(Api::namespaced(client.clone(), namespace), cluster).await {
        Ok(read) => {
            gaps.push(gap(
                DeliveryGapReason::Denied,
                format!("You have no permission to list Pods in every namespace. Only {namespace} was read."),
                None,
            ));
            gaps.extend(
                read.partial()
                    .map(|message| gap(DeliveryGapReason::Truncated, message, Some(namespace))),
            );
            Ok(PodRead {
                pods: read.pods,
                complete: false,
            })
        }
        Err(error) => {
            let failed = read_gap(error, everywhere.clone())?;
            let message = match failed.reason {
                DeliveryGapReason::Denied => "You have no permission to list Pods.",
                _ => "Pods could not be listed.",
            };
            gaps.push(gap(failed.reason, message.into(), Some(namespace)));
            Ok(PodRead::unread())
        }
    }
}

enum End {
    Complete,
    PageLimit,
    /// A later page failed, for example because its token expired.
    Failed,
}

struct Pages {
    pods: Vec<LivePod>,
    /// Every Pod the server returned, with the finished ones that `pods` leaves out.
    read: usize,
    end: End,
}

impl Pages {
    /// Why Pods are left out, or `None` when all were read.
    fn partial(&self) -> Option<String> {
        let read = self.read;
        match self.end {
            End::Complete => None,
            End::PageLimit => Some(format!(
                "The first {read} Pods were read. The rest are unverified."
            )),
            End::Failed => Some(format!(
                "The first {read} Pods were read, then the next page failed. The rest are unverified."
            )),
        }
    }
}

async fn pages(api: Api<Pod>, cluster: &str) -> Result<Pages, AppError> {
    let mut found = Pages {
        pods: Vec::new(),
        read: 0,
        end: End::PageLimit,
    };
    let mut params = list_params().limit(PAGE);
    for page in 0..MAX_PAGES {
        let list = match api.list(&params).await {
            Ok(list) => list,
            // An expired page token leaves the rest unread, not the whole list.
            Err(_) if page > 0 => {
                found.end = End::Failed;
                return Ok(found);
            }
            Err(error) => return Err(error.into()),
        };
        found.read += list.items.len();
        found
            .pods
            .extend(list.items.into_iter().filter_map(|pod| live(cluster, pod)));
        let Some(token) = (list.metadata.continue_).filter(|token| !token.is_empty()) else {
            found.end = End::Complete;
            return Ok(found);
        };
        params = params.continue_token(&token);
    }
    Ok(found)
}

fn live(cluster: &str, pod: Pod) -> Option<LivePod> {
    let status = pod.status.unwrap_or_default();
    // A finished or evicted Pod no longer runs anything.
    if matches!(status.phase.as_deref(), Some("Succeeded" | "Failed")) {
        return None;
    }
    let spec = pod.spec?;
    let find = |statuses: &Option<Vec<ContainerStatus>>, name: &str| {
        statuses
            .iter()
            .flatten()
            .find(|status| status.name == name)
            .cloned()
    };
    let init = spec.init_containers.unwrap_or_default();
    let containers = init
        .into_iter()
        .map(|container| {
            let status = find(&status.init_container_statuses, &container.name);
            (container, status, true)
        })
        .chain(spec.containers.into_iter().map(|container| {
            let status = find(&status.container_statuses, &container.name);
            (container, status, false)
        }))
        .filter_map(|(container, status, init)| {
            let image = container.image?;
            let state = status.as_ref().and_then(|status| status.state.as_ref());
            let finished = state
                .and_then(|state| state.terminated.as_ref())
                .is_some_and(|terminated| init && terminated.exit_code == 0);
            let running = state.is_some_and(|state| state.running.is_some());
            let reason = state.and_then(|state| {
                state
                    .waiting
                    .as_ref()
                    .and_then(|waiting| waiting.reason.clone())
                    .or_else(|| {
                        state
                            .terminated
                            .as_ref()
                            .and_then(|terminated| terminated.reason.clone())
                    })
            });
            Some(Container {
                image: parse_image(&image),
                running: status
                    .as_ref()
                    .map(|status| parse_image(&status.image))
                    .filter(|_| running || finished),
                init,
                started: running || finished,
                shown: DeliveryContainer {
                    name: container.name,
                    init,
                    image,
                    reported_image: status
                        .as_ref()
                        .map(|status| status.image.clone())
                        .filter(|image| !image.is_empty()),
                    image_id: status
                        .as_ref()
                        .map(|status| status.image_id.clone())
                        .filter(|id| !id.is_empty()),
                    ready: status.is_some_and(|status| status.ready),
                    reason,
                },
            })
        })
        .collect();
    Some(LivePod {
        ready: status
            .conditions
            .iter()
            .flatten()
            .any(|condition| condition.type_ == "Ready" && condition.status == "True"),
        object: DeliveryObjectRef {
            cluster: cluster.to_string(),
            api_version: Some("v1".into()),
            kind: "Pod".into(),
            namespace: pod.metadata.namespace,
            name: pod.metadata.name.unwrap_or_default(),
            uid: pod.metadata.uid,
        },
        containers,
    })
}
