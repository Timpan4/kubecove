//! One listed object, reduced to what links it to a source and the revisions it reports.
use super::repository::{Repository, RepositoryKind};
use crate::commands::delivery::argo::report::{Report, application_set_owner};
use crate::commands::delivery::argo::source::{Source, repository};
use crate::commands::delivery::evidence;
use crate::commands::delivery::flux::object::{FluxObject, text};
use crate::commands::delivery::flux::{revisions, source::configured_ref};
use crate::models::{
    DeliveryBasis, DeliveryEvidence, DeliveryObjectRef, DeliveryProvider, DeliveryRevision,
    DeliveryRevisionRole, SourceOrigin,
};
use kube::api::DynamicObject;
use serde_json::Value;

/// Kind, namespace and name of an object in one cluster.
pub(super) type Key = (String, String, String);

pub(super) fn key(object: &DeliveryObjectRef) -> Key {
    (
        object.kind.clone(),
        object.namespace.clone().unwrap_or_default(),
        object.name.clone(),
    )
}

/// An exact reference to an object in the same cluster.
pub(super) struct Input {
    pub(super) key: Key,
    pub(super) links: Vec<DeliveryEvidence>,
    /// The revision of that object it reports it took.
    pub(super) received: Option<DeliveryRevision>,
}

/// A repository it declares by address.
#[derive(Clone)]
pub(super) struct Location {
    pub(super) repository: Option<Repository>,
    pub(super) link: DeliveryEvidence,
    pub(super) origin: SourceOrigin,
    pub(super) applied: Option<DeliveryRevision>,
}

pub(super) struct Owner {
    pub(super) object: DeliveryObjectRef,
    pub(super) link: DeliveryEvidence,
}

pub(super) struct Node {
    pub(super) provider: DeliveryProvider,
    pub(super) object: DeliveryObjectRef,
    pub(super) inputs: Vec<Input>,
    pub(super) locations: Vec<Location>,
    /// The artifact revision it offers to others.
    pub(super) offers: Option<DeliveryRevision>,
    /// Shown when the input that links it reports no revision of its own.
    pub(super) applied: Option<DeliveryRevision>,
    /// Why `applied` may be of another source than the one its spec names.
    pub(super) doubt: Option<&'static str>,
    /// Path it reads from its source.
    pub(super) path: Option<String>,
    /// The `ApplicationSet` that owns it.
    pub(super) owner: Option<Owner>,
}

/// `cluster`, `kind` and the API version come from the list, whose items carry no type.
pub(super) fn read(cluster: &str, api_version: &str, kind: &str, object: DynamicObject) -> Node {
    let reference = DeliveryObjectRef {
        cluster: cluster.to_string(),
        api_version: Some(api_version.to_string()),
        kind: kind.to_string(),
        namespace: object.metadata.namespace.clone(),
        name: object.metadata.name.clone().unwrap_or_default(),
        uid: object.metadata.uid.clone(),
    };
    match kind {
        "Application" => application(reference, &object),
        "ApplicationSet" => application_set(reference, &object),
        _ => flux(&FluxObject::new(&reference, object)),
    }
}

fn revision(
    value: &str,
    evidence: DeliveryEvidence,
    role: DeliveryRevisionRole,
) -> DeliveryRevision {
    DeliveryRevision {
        role,
        value: value.to_string(),
        source_index: None,
        evidence,
    }
}

const SUSPENDED: &str = "It is suspended, and its last report is from before its current spec, so the revision may be of an earlier source.";
const NOT_MADE_BY_LAST_ATTEMPT: &str =
    "Its last attempt did not make the deployed release, which may be of an earlier source.";

pub(super) fn flux(object: &FluxObject) -> Node {
    let reported = |pointer: &str, field: &str, role| {
        object
            .text(pointer)
            .map(|value| revision(value, object.reported(field), role))
    };
    let offers = reported(
        "/status/artifact/revision",
        "status.artifact.revision",
        DeliveryRevisionRole::Available,
    )
    .map(|mut offers| {
        offers.evidence.recorded_at = object
            .text("/status/artifact/lastUpdateTime")
            .map(str::to_string);
        offers
    });
    // Until Flux reconciles a new spec, its reports can be of the source that the old one named.
    let release = object.reference.kind == "HelmRelease";
    let reconciled = object.reconciled() && (!release || revisions::attempted_spec(object));
    // A hold can last, so what it last reported is still shown, but compared with nothing.
    let held = object.suspended() && !reconciled;
    let mut applied = None;
    let mut inputs = Vec::new();
    match object.reference.kind.as_str() {
        "Kustomization" => {
            applied = last_applied(object).filter(|_| reconciled || held);
            inputs.extend(input(
                object,
                "/spec/sourceRef",
                applied.clone().filter(|_| reconciled),
            ));
        }
        "HelmRelease" => {
            applied = last_applied(object).filter(|_| reconciled || held);
            inputs = release_inputs(object, applied.as_ref().filter(|_| reconciled));
        }
        "HelmChart" => {
            applied = reported(
                "/status/observedSourceArtifactRevision",
                "status.observedSourceArtifactRevision",
                DeliveryRevisionRole::Applied,
            )
            .filter(|_| reconciled || held);
            inputs.extend(input(
                object,
                "/spec/sourceRef",
                applied.clone().filter(|_| reconciled),
            ));
        }
        "ArtifactGenerator" => {
            let count = array(&object.data, "/spec/sources").len();
            // It reports one digest for all its sources together.
            inputs.extend((0..count).filter_map(|index| {
                let mut input = input(object, &format!("/spec/sources/{index}"), None)?;
                input.links[0].field = format!("spec.sources[{index}]");
                Some(input)
            }));
        }
        "ExternalArtifact" => {
            applied.clone_from(&offers);
            inputs.extend(
                input(object, "/spec/sourceRef", None)
                    .filter(|input| input.key.0 == "ArtifactGenerator"),
            );
        }
        "GitRepository" => {
            applied.clone_from(&offers);
            let count = array(&object.data, "/spec/include").len();
            // The status lists what it included by position, for the spec it last reconciled.
            inputs.extend((0..count).filter_map(|index| {
                let name = object.text(&format!("/spec/include/{index}/repository/name"))?;
                let field = format!("status.includedArtifacts[{index}].revision");
                Some(Input {
                    key: (
                        "GitRepository".into(),
                        object.namespace().to_string(),
                        name.to_string(),
                    ),
                    links: vec![object.declared(&format!("spec.include[{index}].repository"))],
                    received: reconciled
                        .then(|| {
                            reported(
                                &format!("/status/includedArtifacts/{index}/revision"),
                                &field,
                                DeliveryRevisionRole::Applied,
                            )
                        })
                        .flatten(),
                })
            }));
        }
        _ => applied.clone_from(&offers),
    }
    let doubt = if applied.is_none() {
        None
    } else if held {
        Some(SUSPENDED)
    } else {
        (release && !revisions::made_by_last_attempt(object)).then_some(NOT_MADE_BY_LAST_ATTEMPT)
    };
    Node {
        provider: DeliveryProvider::Flux,
        doubt,
        inputs,
        locations: flux_location(object, offers.as_ref().filter(|_| reconciled))
            .into_iter()
            .collect(),
        offers,
        applied,
        path: object.text("/spec/path").map(str::to_string),
        owner: None,
        object: object.reference.clone(),
    }
}

fn last_applied(object: &FluxObject) -> Option<DeliveryRevision> {
    revisions::reported(object, None, Some(0))
        .into_iter()
        .find(|revision| revision.role == DeliveryRevisionRole::Applied)
        .map(|revision| DeliveryRevision {
            source_index: None,
            ..revision
        })
}

/// The typed reference at `pointer`. Without a namespace it means the object's own.
fn input(object: &FluxObject, pointer: &str, received: Option<DeliveryRevision>) -> Option<Input> {
    let reference = object.data.pointer(pointer)?;
    Some(Input {
        key: (
            text(reference, "/kind")?.to_string(),
            text(reference, "/namespace")
                .unwrap_or(object.namespace())
                .to_string(),
            text(reference, "/name")?.to_string(),
        ),
        links: vec![object.declared(&pointer.trim_start_matches('/').replace('/', "."))],
        received,
    })
}

/// A release takes a chart directly, or from the `HelmChart` that Flux generates for it. The
/// template's repository comes last, for when that chart was not read.
fn release_inputs(object: &FluxObject, applied: Option<&DeliveryRevision>) -> Vec<Input> {
    if let Some(chart) = input(object, "/spec/chartRef", applied.cloned()) {
        return vec![chart];
    }
    let Some(template) = input(object, "/spec/chart/spec/sourceRef", None) else {
        return Vec::new();
    };
    // `<namespace>/<name>`: any other kind has three parts and comes from `chartRef`.
    // Flux makes the chart in the namespace of the repository, so one elsewhere is from an earlier
    // template.
    let generated = object
        .text("/status/helmChart")
        .and_then(|chart| chart.split_once('/'))
        .filter(|(namespace, name)| !name.contains('/') && *namespace == template.key.1)
        .map(|(namespace, name)| Input {
            key: ("HelmChart".into(), namespace.to_string(), name.to_string()),
            links: std::iter::once(object.reported("status.helmChart"))
                .chain(template.links.iter().cloned())
                .collect(),
            received: applied.cloned(),
        });
    generated.into_iter().chain([template]).collect()
}

/// Where a Flux source fetches from.
fn flux_location(object: &FluxObject, offers: Option<&DeliveryRevision>) -> Option<Location> {
    let (kind, field) = match object.reference.kind.as_str() {
        "GitRepository" => (RepositoryKind::Git, "spec.url"),
        "OCIRepository" => (RepositoryKind::Oci, "spec.url"),
        "HelmRepository" => {
            let registry = object.text("/spec/type") == Some("oci")
                || object
                    .text("/spec/url")
                    .is_some_and(|url| url.starts_with("oci://"));
            let kind = if registry {
                RepositoryKind::HelmOci
            } else {
                RepositoryKind::Helm
            };
            (kind, "spec.url")
        }
        "Bucket" => (RepositoryKind::Bucket, "spec.bucketName"),
        _ => return None,
    };
    let address = if kind == RepositoryKind::Bucket {
        let endpoint = object.text("/spec/endpoint")?.trim_end_matches('/');
        format!("{endpoint}/{}", object.text("/spec/bucketName")?)
    } else {
        object.text("/spec/url")?.to_string()
    };
    Some(Location {
        repository: Repository::new(kind, &address),
        link: evidence(DeliveryBasis::Inferred, &object.reference, field),
        origin: SourceOrigin {
            label: repository(&address),
            path: None,
            chart: None,
            configured: configured_ref(0, object).map(|configured| DeliveryRevision {
                source_index: None,
                ..configured
            }),
            available: offers.cloned(),
        },
        applied: offers.cloned(),
    })
}

fn application(reference: DeliveryObjectRef, object: &DynamicObject) -> Node {
    let report = Report::new(&reference.cluster, object);
    let sources = Source::all(object.data.get("spec").unwrap_or(&Value::Null));
    let available = report.role(DeliveryRevisionRole::Available);
    let applied = report.role(DeliveryRevisionRole::Applied);
    // Argo CD adds no history when a new commit changes nothing, but it is in sync with it.
    let synced = report.text("/status/sync/status") == Some("Synced");
    // A revision without an index is of a source the spec no longer names.
    let at = |revisions: &[DeliveryRevision], index: usize| {
        revisions
            .iter()
            .find(|revision| revision.source_index == Some(index))
            .cloned()
    };
    let locations = sources
        .iter()
        .enumerate()
        .map(|(index, source)| {
            let available = at(&available, index);
            Location {
                applied: available
                    .clone()
                    .filter(|_| synced)
                    .map(|revision| DeliveryRevision {
                        role: DeliveryRevisionRole::Applied,
                        ..revision
                    })
                    .or_else(|| at(&applied, index)),
                ..argo_location(&reference, source, &source.field(), available)
            }
        })
        .chain(dry_source(&reference, &object.data, "spec"))
        .collect();
    let owner = application_set_owner(&object.metadata).map(|(index, owner)| Owner {
        object: DeliveryObjectRef {
            cluster: reference.cluster.clone(),
            api_version: Some(owner.api_version.clone()),
            kind: owner.kind.clone(),
            namespace: reference.namespace.clone(),
            name: owner.name.clone(),
            uid: Some(owner.uid.clone()),
        },
        link: evidence(
            DeliveryBasis::LiveObservation,
            &reference,
            &format!("metadata.ownerReferences[{index}]"),
        ),
    });
    Node {
        provider: DeliveryProvider::Argo,
        inputs: Vec::new(),
        locations,
        offers: None,
        applied: None,
        doubt: None,
        path: None,
        owner,
        object: reference,
    }
}

/// The sources its template declares and the repositories its Git generators read.
fn application_set(reference: DeliveryObjectRef, object: &DynamicObject) -> Node {
    let template = object
        .data
        .pointer("/spec/template/spec")
        .unwrap_or(&Value::Null);
    let mut locations: Vec<_> = Source::all(template)
        .iter()
        .map(|source| {
            let field = source.field().replacen("spec.", "spec.template.spec.", 1);
            argo_location(&reference, source, &field, None)
        })
        .chain(dry_source(&reference, &object.data, "spec.template.spec"))
        .collect();
    if let Some(generators) = object.data.pointer("/spec/generators") {
        git_generators(&reference, generators, "spec.generators", &mut locations);
    }
    Node {
        provider: DeliveryProvider::Argo,
        inputs: Vec::new(),
        locations,
        offers: None,
        applied: None,
        doubt: None,
        path: None,
        owner: None,
        object: reference,
    }
}

/// Git generators at any level of a matrix or merge generator.
fn git_generators(
    reference: &DeliveryObjectRef,
    value: &Value,
    field: &str,
    locations: &mut Vec<Location>,
) {
    for (index, generator) in array(value, "").iter().enumerate() {
        let field = format!("{field}[{index}]");
        if let Some(repo) = text(generator, "/git/repoURL") {
            locations.push(Location {
                repository: Repository::new(RepositoryKind::Git, repo),
                link: evidence(
                    DeliveryBasis::Inferred,
                    reference,
                    &format!("{field}.git.repoURL"),
                ),
                origin: SourceOrigin {
                    label: repository(repo),
                    path: None,
                    chart: None,
                    configured: text(generator, "/git/revision").map(|target| {
                        revision(
                            target,
                            evidence(
                                DeliveryBasis::Declared,
                                reference,
                                &format!("{field}.git.revision"),
                            ),
                            DeliveryRevisionRole::Configured,
                        )
                    }),
                    available: None,
                },
                applied: None,
            });
        }
        for nested in ["matrix", "merge"] {
            if let Some(generators) = generator.pointer(&format!("/{nested}/generators")) {
                let field = format!("{field}.{nested}.generators");
                git_generators(reference, generators, &field, locations);
            }
        }
    }
}

/// The source hydrator reads one branch and syncs another. A change arrives through the first.
fn dry_source(reference: &DeliveryObjectRef, data: &Value, spec: &str) -> Option<Location> {
    let field = format!("{spec}.sourceHydrator.drySource");
    let source = data.pointer(&format!("/{}", field.replace('.', "/")))?;
    let repo = text(source, "/repoURL")?;
    Some(Location {
        repository: Repository::new(RepositoryKind::Git, repo),
        link: evidence(
            DeliveryBasis::Inferred,
            reference,
            &format!("{field}.repoURL"),
        ),
        origin: SourceOrigin {
            label: repository(repo),
            path: text(source, "/path").map(str::to_string),
            chart: None,
            configured: text(source, "/targetRevision").map(|target| {
                revision(
                    target,
                    evidence(
                        DeliveryBasis::Declared,
                        reference,
                        &format!("{field}.targetRevision"),
                    ),
                    DeliveryRevisionRole::Configured,
                )
            }),
            available: None,
        },
        applied: None,
    })
}

fn argo_location(
    reference: &DeliveryObjectRef,
    source: &Source<'_>,
    field: &str,
    available: Option<DeliveryRevision>,
) -> Location {
    let registry = source.repo().starts_with("oci://") || !source.repo().contains("://");
    let kind = match (source.chart().is_empty(), registry) {
        (true, _) if source.repo().starts_with("oci://") => RepositoryKind::Oci,
        (true, _) => RepositoryKind::Git,
        (false, true) => RepositoryKind::HelmOci,
        (false, false) => RepositoryKind::Helm,
    };
    let filled = |value: &str| Some(value.to_string()).filter(|value| !value.is_empty());
    Location {
        repository: Repository::new(kind, source.repo()),
        link: evidence(
            DeliveryBasis::Inferred,
            reference,
            &format!("{field}.repoURL"),
        ),
        origin: SourceOrigin {
            label: repository(source.repo()),
            path: filled(source.path()),
            chart: filled(source.chart()),
            configured: filled(source.target()).map(|target| {
                revision(
                    &target,
                    evidence(
                        DeliveryBasis::Declared,
                        reference,
                        &format!("{field}.{}", source.revision_field()),
                    ),
                    DeliveryRevisionRole::Configured,
                )
            }),
            available,
        },
        applied: None,
    }
}

fn array<'a>(value: &'a Value, pointer: &str) -> &'a [Value] {
    value
        .pointer(pointer)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}
