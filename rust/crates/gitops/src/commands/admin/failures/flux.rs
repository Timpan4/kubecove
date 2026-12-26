//! Flux: groups by source object and controller, also through `spec.dependsOn`.
use super::controllers::{cause, id, outages};
use super::{Groups, affect, waiting};
use crate::commands::admin::lists::Listed;
use crate::commands::delivery::argo::report::items;
use crate::commands::delivery::flux::object::{Condition, FluxObject, group_of, text, title};
use crate::models::{
    DeliveryObjectRef, GitOpsAffectedConsumer, GitOpsAffectedState, GitOpsCauseKind,
    GitOpsControllerInstance, GitOpsFailureCause, GitOpsIndependentFailure, GitOpsProvider,
};
use serde_json::Value;

const FLUX: GitOpsProvider = GitOpsProvider::Flux;
/// Reasons a controller gives when the source has no usable artifact. `AccessDenied` is not one:
/// the source works, and this consumer may not use it.
const SOURCE_REASONS: [&str; 2] = ["ArtifactFailed", "SourceNotReady"];

/// A source that delivers nothing new.
struct Broken {
    /// By name only when the user may not read it.
    reference: DeliveryObjectRef,
    readable: bool,
    message: String,
    since: Option<String>,
}

pub(super) fn collect(
    cluster: &str,
    listed: &[Listed],
    instances: &[GitOpsControllerInstance],
    groups: &mut Groups,
    independent: &mut Vec<GitOpsIndependentFailure>,
) {
    let mut consumers = Vec::new();
    let mut sources = Vec::new();
    for list in listed {
        let into = match list.kind.as_str() {
            "Kustomization" | "HelmRelease" => &mut consumers,
            kind if group_of(kind) == Some(super::SOURCE) => &mut sources,
            _ => continue,
        };
        into.extend(
            list.objects
                .iter()
                .map(|object| FluxObject::new(&list.reference(cluster, object), object.clone())),
        );
    }
    // Flux does not work on a suspended object, so its old report says nothing about now.
    consumers.retain(|consumer| !consumer.suspended());
    consumers.sort_by_cached_key(FluxObject::title);

    waiting_for_controllers(cluster, &consumers, instances, groups);
    for source in &sources {
        if let Some(broken) = broken(source)
            && upstream(source, &sources).is_none()
        {
            // Listed also when nothing readable uses it.
            add_source(groups, &broken);
        }
    }

    let mut open = Vec::new();
    for consumer in &consumers {
        let failed = consumer.ready().filter(|ready| ready.is("False"));
        let blames_source = failed
            .as_ref()
            .is_some_and(|ready| SOURCE_REASONS.iter().any(|reason| ready.reason == *reason));
        let declared = source_of(consumer);
        let cause = made_chart(consumer)
            .iter()
            .chain(&declared)
            .find_map(|source| root(source, &sources))
            .or_else(|| {
                // Only the consumer's own report shows that a source nobody read has failed.
                let source = declared.as_ref().filter(|_| blames_source)?;
                let seen = sources.iter().any(|known| same(&known.reference, source));
                (!seen).then(|| unseen(source.clone(), listed))
            });
        if let Some(broken) = &cause {
            let affected = if blames_source {
                failing(consumer, None)
            } else {
                waiting(&consumer.reference, None)
            };
            affect(add_source(groups, broken), affected);
        }
        if failed.is_some() && !(blames_source && cause.is_some()) {
            open.push(consumer);
        }
    }
    through_dependencies(&mut open, groups);
    independent.extend(open.into_iter().filter_map(|consumer| {
        let ready = consumer.ready()?;
        Some(GitOpsIndependentFailure {
            provider: FLUX,
            object: consumer.reference.clone(),
            project: None,
            message: ready.text(),
            since: ready.recorded_at.map(str::to_owned),
        })
    }));
}

fn waiting_for_controllers(
    cluster: &str,
    consumers: &[FluxObject<'_>],
    instances: &[GitOpsControllerInstance],
    groups: &mut Groups,
) {
    // With several installations nothing says which one reconciles an object.
    let certain = instances.len() == 1;
    for outage in instances
        .iter()
        .flat_map(|instance| outages(cluster, instance))
    {
        let (kinds, result): (&[&str], _) = match outage.component.as_str() {
            "source-controller" => (
                &["Kustomization", "HelmRelease"],
                "Flux fetches nothing new for these objects",
            ),
            "kustomize-controller" => (&["Kustomization"], "Flux does not reconcile these objects"),
            "helm-controller" => (&["HelmRelease"], "Flux does not reconcile these objects"),
            _ => continue,
        };
        let group = groups.cause(
            id(FLUX, &outage.namespace, &outage.component),
            cause(
                FLUX,
                &outage.namespace,
                &outage.component,
                outage.object.clone(),
            ),
            outage.message(result),
            outage.since.clone(),
        );
        for consumer in consumers
            .iter()
            .filter(|consumer| certain && kinds.contains(&consumer.reference.kind.as_str()))
        {
            affect(group, waiting(&consumer.reference, None));
        }
    }
}

/// Moves each object that waits for an affected dependency into the group of that dependency,
/// until nothing moves. A dependency that failed on its own shares no cause, so its dependents stay.
fn through_dependencies(open: &mut Vec<&FluxObject<'_>>, groups: &mut Groups) {
    loop {
        let before = open.len();
        open.retain(|consumer| {
            let depends = consumer
                .ready()
                .is_some_and(|ready| ready.reason == "DependencyNotReady");
            if !depends {
                return true;
            }
            let wanted = dependencies(consumer);
            let mut held = false;
            for group in groups
                .0
                .values_mut()
                .filter(|group| group.cause.kind == GitOpsCauseKind::Source)
            {
                let via = group.affected.iter().find(|known| {
                    known.state == GitOpsAffectedState::Failing
                        && wanted.iter().any(|wanted| same(&known.object, wanted))
                });
                if let Some(via) = via.map(|known| known.object.clone()) {
                    affect(group, failing(consumer, Some(via)));
                    held = true;
                }
            }
            !held
        });
        if open.len() == before {
            return;
        }
    }
}

fn add_source<'a>(
    groups: &'a mut Groups,
    broken: &Broken,
) -> &'a mut crate::models::GitOpsFailureGroup {
    let label = title(&broken.reference);
    let place = broken.reference.namespace.as_deref().unwrap_or_default();
    groups.cause(
        format!(
            "flux:source:{}/{place}/{}",
            broken.reference.kind, broken.reference.name
        ),
        GitOpsFailureCause {
            provider: FLUX,
            kind: GitOpsCauseKind::Source,
            label,
            object: broken.readable.then(|| broken.reference.clone()),
        },
        broken.message.clone(),
        broken.since.clone(),
    )
}

fn failing(consumer: &FluxObject<'_>, via: Option<DeliveryObjectRef>) -> GitOpsAffectedConsumer {
    let ready = consumer.ready();
    GitOpsAffectedConsumer {
        object: consumer.reference.clone(),
        project: None,
        state: GitOpsAffectedState::Failing,
        message: ready.as_ref().map(Condition::text),
        since: ready.and_then(|ready| ready.recorded_at.map(str::to_owned)),
        via,
    }
}

fn broken(source: &FluxObject<'_>) -> Option<Broken> {
    let ready = source.ready().filter(|ready| ready.is("False"))?;
    (!source.suspended()).then(|| Broken {
        reference: source.reference.clone(),
        readable: true,
        message: format!("{} reports: {}", source.title(), ready.text()),
        since: ready.recorded_at.map(str::to_owned),
    })
}

/// The failed source that `reference` leads to. A chart fails with the repository it comes from.
fn root(reference: &DeliveryObjectRef, sources: &[FluxObject<'_>]) -> Option<Broken> {
    let source = sources
        .iter()
        .find(|known| same(&known.reference, reference))?;
    upstream(source, sources).or_else(|| broken(source))
}

fn upstream(source: &FluxObject<'_>, sources: &[FluxObject<'_>]) -> Option<Broken> {
    let from = (source.reference.kind == "HelmChart")
        .then(|| referenced(source, "/spec/sourceRef"))
        .flatten()?;
    sources
        .iter()
        .find(|known| same(&known.reference, &from))
        .and_then(broken)
}

/// A source that was not among the ones read: removed, denied or of a kind that is not served.
fn unseen(reference: DeliveryObjectRef, listed: &[Listed]) -> Broken {
    let read_all = listed
        .iter()
        .any(|listed| listed.kind == reference.kind && listed.gaps.is_empty());
    let state = if read_all {
        "was not found"
    } else {
        "could not be read, and its consumers report that it is not ready"
    };
    Broken {
        message: format!("{} {state}.", title(&reference)),
        reference,
        readable: false,
        since: None,
    }
}

/// The `HelmChart` that Flux made for the chart template of a `HelmRelease`.
fn made_chart(consumer: &FluxObject<'_>) -> Option<DeliveryObjectRef> {
    consumer.data.pointer("/spec/chart")?;
    let (namespace, name) = consumer.text("/status/helmChart")?.split_once('/')?;
    Some(DeliveryObjectRef {
        cluster: consumer.reference.cluster.clone(),
        api_version: None,
        kind: "HelmChart".into(),
        namespace: Some(namespace.to_owned()),
        name: name.to_owned(),
        uid: None,
    })
}

/// The source object the spec of `consumer` names.
fn source_of(consumer: &FluxObject<'_>) -> Option<DeliveryObjectRef> {
    [
        "/spec/sourceRef",
        "/spec/chartRef",
        "/spec/chart/spec/sourceRef",
    ]
    .into_iter()
    .find_map(|pointer| referenced(consumer, pointer))
}

fn referenced(object: &FluxObject<'_>, pointer: &str) -> Option<DeliveryObjectRef> {
    let value = object.data.pointer(pointer)?;
    named(object, text(value, "/kind")?, value)
}

fn dependencies(consumer: &FluxObject<'_>) -> Vec<DeliveryObjectRef> {
    items(&consumer.data, "/spec/dependsOn")
        .iter()
        .filter_map(|value| named(consumer, &consumer.reference.kind, value))
        .collect()
}

/// A reference without a namespace means the one of the object that holds it.
fn named(object: &FluxObject<'_>, kind: &str, value: &Value) -> Option<DeliveryObjectRef> {
    Some(DeliveryObjectRef {
        cluster: object.reference.cluster.clone(),
        api_version: None,
        kind: kind.to_owned(),
        namespace: text(value, "/namespace")
            .map(str::to_owned)
            .or_else(|| object.reference.namespace.clone()),
        name: text(value, "/name")?.to_owned(),
        uid: None,
    })
}

fn same(one: &DeliveryObjectRef, other: &DeliveryObjectRef) -> bool {
    one.kind == other.kind && one.namespace == other.namespace && one.name == other.name
}
