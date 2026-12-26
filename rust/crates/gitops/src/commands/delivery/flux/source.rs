//! Where a Flux object gets its content: each source by exact reference, what it is configured to
//! fetch, the artifact it offers and why it cannot offer a newer one.
use super::object::{FluxObject, GENERATOR_GROUP, Reader, text, title, without_credentials};
use crate::commands::delivery::argo::source::repository;
use crate::commands::delivery::evidence;
use crate::models::{
    AppError, DeliveryBasis, DeliveryBlocker, DeliveryBlockerKind, DeliveryEvidence, DeliveryGap,
    DeliveryGapReason, DeliveryObjectRef, DeliveryRevision, DeliveryRevisionRole, DeliverySource,
};
use serde_json::{Value, json};

/// Inputs read for one `ArtifactGenerator`.
const MAX_GENERATOR_SOURCES: usize = 8;

pub(super) struct Source {
    pub(super) reference: DeliveryObjectRef,
    /// The field that names this source.
    named_by: DeliveryEvidence,
    /// `None` when it could not be read. The reason is in the gaps.
    pub(super) object: Option<FluxObject<'static>>,
    missing: bool,
}

/// The source a controller consumes first, then the sources that one is made from.
/// What a controller applies next: one artifact of one source object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SourceArtifact {
    pub(crate) title: String,
    uid: String,
    revision: String,
    digest: Option<String>,
}

#[derive(Default)]
pub(in crate::commands::delivery) struct Sources {
    pub(super) chain: Vec<Source>,
    pub(super) gaps: Vec<DeliveryGap>,
    /// Inputs exist that were not read.
    partial: bool,
    /// Flux may not use the reference.
    pub(super) refused: bool,
}

/// A reference a spec or status holds, with its default namespace applied.
struct Named {
    reference: DeliveryObjectRef,
    evidence: DeliveryEvidence,
}

/// Resolves the sources of `object`. With `refused`, the controller reports that it may not use
/// the reference, so what that source offers is not available to it and is not read.
pub(in crate::commands::delivery) async fn resolve(
    reader: &Reader<'_>,
    object: &FluxObject<'_>,
    refused: Option<String>,
) -> Result<Sources, AppError> {
    let mut sources = Sources::default();
    // The chart template names the repository the chart will come from.
    let template = named(reader, object, "/spec/chart/spec/sourceRef");
    let first = direct(reader, object);
    let refused = refused.filter(|message| {
        let reference = template.as_ref().or(first.as_ref());
        reference.is_none_or(|named| still_refused(object, &named.reference, message))
    });
    if let Some(message) = refused {
        // A refused template is why a HelmRelease has no chart, or still names an earlier one.
        if let Some(reference) = template.or(first) {
            sources.refuse(reference, &message);
        }
        return Ok(sources);
    }
    let Some(first) = first else {
        sources.gaps.push(DeliveryGap {
            reason: DeliveryGapReason::NotReported,
            message: format!("{} names no source object yet.", object.title()),
            object: Some(object.reference.clone()),
        });
        if let Some(template) = template {
            sources.read(reader, template).await?;
        }
        return Ok(sources);
    };
    sources.read(reader, first).await?;
    if let Some(template) = template
        && let Some(outdated) = sources.outdated_chart(object, &template)
    {
        // What the old chart offers and what stops it say nothing about the current template.
        sources = Sources::default();
        sources.gaps.push(DeliveryGap {
            reason: DeliveryGapReason::NotReported,
            message: format!(
                "{} still names {}, which was made from an earlier chart template. Flux has not updated the chart yet.",
                object.title(),
                title(&outdated)
            ),
            object: Some(object.reference.clone()),
        });
        sources.read(reader, template).await?;
        return Ok(sources);
    }
    sources.read_generator(reader).await?;
    // A HelmChart is built from a repository or a bucket in its own namespace.
    if let Some(Source {
        object: Some(chart),
        ..
    }) = sources.chain.first()
        && chart.reference.kind == "HelmChart"
        && let Some(upstream) = named(reader, chart, "/spec/sourceRef")
    {
        sources.read(reader, upstream).await?;
    }
    Ok(sources)
}

/// Whether a refusal is about `reference`. A suspended object keeps the refusal of the reference it
/// had, so there it does not count when it names another object.
fn still_refused(object: &FluxObject, reference: &DeliveryObjectRef, message: &str) -> bool {
    let Some((kind, namespace, name)) = refused_object(message).filter(|_| object.suspended())
    else {
        return true;
    };
    // For a chart template, helm-controller names the HelmChart it would make in the namespace of
    // the repository: `<release namespace>-<release name>`.
    let generated = || {
        object.data.pointer("/spec/chart/spec").is_some()
            && name
                .strip_prefix(object.namespace())
                .is_some_and(|rest| rest.strip_prefix('-') == Some(object.reference.name.as_str()))
    };
    reference.namespace.as_deref() == Some(namespace)
        && ((reference.kind == kind && reference.name == name)
            || (kind == "HelmChart" && generated()))
}

/// The kind, namespace and name in a refusal. The controllers and their versions write
/// `can't access 'Kind/namespace/name'`, `cannot access Kind/namespace/name` and
/// `cannot access Kind namespace/name`.
fn refused_object(message: &str) -> Option<(&str, &str, &str)> {
    let (_, named) = message.split_once(" access ")?;
    let mut words = named
        .split([' ', '\'', ',', ':'])
        .filter(|word| !word.is_empty());
    let first = words.next()?;
    let (kind, path) = match first.split_once('/') {
        Some(parts) => parts,
        None => (first, words.next()?),
    };
    let (namespace, name) = path.split_once('/')?;
    kind.starts_with(|first: char| first.is_ascii_uppercase())
        .then_some((kind, namespace, name))
}

fn direct(reader: &Reader<'_>, object: &FluxObject) -> Option<Named> {
    if object.reference.kind == "Kustomization" {
        return named(reader, object, "/spec/sourceRef");
    }
    if let Some(chart_ref) = named(reader, object, "/spec/chartRef") {
        return Some(chart_ref);
    }
    // `<namespace>/<name>` of a generated HelmChart, or `<kind>/<namespace>/<name>`.
    let parts: Vec<_> = object.text("/status/helmChart")?.split('/').collect();
    let (kind, namespace, name) = match parts.as_slice() {
        [namespace, name] => ("HelmChart", *namespace, *name),
        [kind, namespace, name] => (*kind, *namespace, *name),
        _ => return None,
    };
    Some(Named {
        reference: reader.reference(kind, namespace, name),
        evidence: object.reported("status.helmChart"),
    })
}

/// The typed reference at `pointer`. A reference without a namespace means the object's own.
fn named(reader: &Reader<'_>, object: &FluxObject, pointer: &str) -> Option<Named> {
    let reference = object.data.pointer(pointer)?;
    Some(Named {
        reference: reader.reference(
            text(reference, "/kind")?,
            text(reference, "/namespace").unwrap_or(object.namespace()),
            text(reference, "/name")?,
        ),
        evidence: object.declared(&pointer.trim_start_matches('/').replace('/', ".")),
    })
}

impl Sources {
    fn refuse(&mut self, named: Named, message: &str) {
        self.refused = true;
        self.gaps.push(DeliveryGap {
            reason: DeliveryGapReason::Denied,
            message: format!(
                "Flux refuses the reference to {}: {message}",
                title(&named.reference)
            ),
            object: Some(named.reference.clone()),
        });
        self.chain.push(Source {
            reference: named.reference,
            named_by: named.evidence,
            object: None,
            missing: false,
        });
    }

    async fn read(&mut self, reader: &Reader<'_>, named: Named) -> Result<(), AppError> {
        let mut source = Source {
            reference: named.reference,
            named_by: named.evidence,
            object: None,
            missing: false,
        };
        match reader.get(&source.reference).await? {
            Ok(object) => {
                source.reference = object.reference.clone();
                source.object = Some(object);
            }
            Err(gap) => {
                source.missing = gap.reason == DeliveryGapReason::Missing;
                self.gaps.push(gap);
            }
        }
        self.chain.push(source);
        Ok(())
    }

    /// The chart in the status of `object` when it was not made from its current `template`.
    /// helm-controller copies the template to a `HelmChart` in the namespace of its repository.
    fn outdated_chart(&self, object: &FluxObject, template: &Named) -> Option<DeliveryObjectRef> {
        let source = self
            .chain
            .first()
            .filter(|source| source.named_by.field == "status.helmChart")?;
        let elsewhere = source.reference.kind != "HelmChart"
            || source.reference.namespace != template.reference.namespace;
        let differs = |chart: &FluxObject| {
            let same = |field: &str, default: Option<&str>| {
                chart.text(&format!("/spec/{field}")).or(default)
                    == object
                        .text(&format!("/spec/chart/spec/{field}"))
                        .or(default)
            };
            // Options that change what is built. An older chart leaves out the ones at their default.
            let same_option = |field: &str, default: Value| {
                let option = |object: &FluxObject, parent: &str| {
                    let value = object.data.pointer(&format!("{parent}/{field}")).cloned();
                    value
                        .filter(|value| !value.is_null())
                        .unwrap_or(default.clone())
                };
                option(chart, "/spec") == option(object, "/spec/chart/spec")
            };
            !(same("chart", None)
                && same("version", Some("*"))
                && same("sourceRef/kind", None)
                && same("sourceRef/name", None)
                && same("reconcileStrategy", Some("ChartVersion"))
                && same_option("valuesFiles", json!([]))
                && same_option("ignoreMissingValuesFiles", json!(false))
                && same_option("verify", Value::Null))
        };
        (elsewhere || source.object.as_ref().is_some_and(differs)).then(|| source.reference.clone())
    }

    /// Follows an `ExternalArtifact` to the `ArtifactGenerator` that writes it and its inputs.
    /// Another producer is a gap.
    async fn read_generator(&mut self, reader: &Reader<'_>) -> Result<(), AppError> {
        let Some(artifact) = self.chain.first().and_then(|source| source.object.as_ref()) else {
            return Ok(());
        };
        if artifact.reference.kind != "ExternalArtifact" {
            return Ok(());
        }
        let made_by_generator = artifact.text("/spec/sourceRef/kind") == Some("ArtifactGenerator")
            && artifact
                .text("/spec/sourceRef/apiVersion")
                .is_none_or(|version| version.split('/').next() == Some(GENERATOR_GROUP));
        let producer = named(reader, artifact, "/spec/sourceRef").filter(|_| made_by_generator);
        let Some(producer) = producer else {
            self.partial = true;
            self.gaps.push(DeliveryGap {
                reason: DeliveryGapReason::NotReported,
                message: format!(
                    "{} names no ArtifactGenerator that KubeCove can follow, so its inputs are unverified.",
                    artifact.title()
                ),
                object: Some(artifact.reference.clone()),
            });
            return Ok(());
        };
        self.read(reader, producer).await?;
        let Some(generator) = self.chain.last().and_then(|source| source.object.as_ref()) else {
            return Ok(());
        };
        let total = generator
            .data
            .pointer("/spec/sources")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let inputs: Vec<_> = (0..total.min(MAX_GENERATOR_SOURCES))
            .filter_map(|index| {
                let mut input = named(reader, generator, &format!("/spec/sources/{index}"))?;
                input.evidence.field = format!("spec.sources[{index}]");
                Some(input)
            })
            .collect();
        if total > MAX_GENERATOR_SOURCES {
            self.partial = true;
            self.gaps.push(DeliveryGap {
                reason: DeliveryGapReason::Truncated,
                message: format!(
                    "Read {MAX_GENERATOR_SOURCES} of {total} inputs of {}. The rest are unverified.",
                    generator.title()
                ),
                object: Some(generator.reference.clone()),
            });
        }
        for input in inputs {
            self.read(reader, input).await?;
        }
        Ok(())
    }

    /// The source the controller consumes. A chart template's repository is not that.
    fn consumed(&self) -> Option<&Source> {
        self.chain
            .first()
            .filter(|source| source.named_by.field != "spec.chart.spec.sourceRef")
    }

    /// Whether the first source is the one the reported revisions came from.
    pub(super) fn consumes_any(&self) -> bool {
        self.consumed().is_some()
    }

    /// The revision of the artifact the controller can use now. A failed fetch leaves it in place.
    pub(super) fn available(&self) -> Option<DeliveryRevision> {
        let source = self.consumed()?.object.as_ref()?;
        Some(DeliveryRevision {
            role: DeliveryRevisionRole::Available,
            value: source.text("/status/artifact/revision")?.to_string(),
            source_index: Some(0),
            evidence: DeliveryEvidence {
                recorded_at: source
                    .text("/status/artifact/lastUpdateTime")
                    .map(str::to_string),
                ..source.reported("status.artifact.revision")
            },
        })
    }

    /// The exact artifact behind [`Self::available`].
    pub(in crate::commands::delivery) fn artifact(&self) -> Option<SourceArtifact> {
        let source = self.consumed()?.object.as_ref()?;
        Some(SourceArtifact {
            title: source.title(),
            uid: source.reference.uid.clone()?,
            revision: source.text("/status/artifact/revision")?.to_string(),
            digest: source.text("/status/artifact/digest").map(str::to_string),
        })
    }

    /// Whether every source was read. An unread one can hide a failed fetch.
    pub(super) fn complete(&self) -> bool {
        !self.partial && self.chain.iter().all(|source| source.object.is_some())
    }

    /// Whether every source read finished with its current spec, so its artifact is the wanted
    /// one. Suspending changes the spec too, and the hold is reported on its own.
    pub(super) fn current(&self) -> bool {
        self.chain
            .iter()
            .filter_map(|source| source.object.as_ref())
            .all(|object| {
                if object.suspended() || is_oci_address(object) {
                    return true;
                }
                let ready = object.ready();
                let observed = if reports_generation(object) {
                    object.generation_observed()
                } else {
                    ready.as_ref().is_none_or(|ready| ready.current)
                };
                observed && ready.is_none_or(|ready| !ready.is("Unknown"))
            })
    }

    /// Whether a suspended source is pinned to another commit or digest than its artifact has, so
    /// what it offers is known not to be the wanted revision.
    pub(super) fn pinned_elsewhere(&self) -> bool {
        self.chain
            .iter()
            .filter_map(|source| source.object.as_ref())
            .filter(|source| source.suspended())
            .any(|source| {
                let pin = match source.reference.kind.as_str() {
                    "GitRepository" => source.text("/spec/ref/commit"),
                    "OCIRepository" => source.text("/spec/ref/digest"),
                    _ => None,
                };
                // `main@sha1:<commit>`, or `main/<commit>` from an older controller.
                let hash = |revision: &str| {
                    let start = revision.rfind([':', '/', '@']).map_or(0, |at| at + 1);
                    revision[start..].to_ascii_lowercase()
                };
                pin.zip(source.text("/status/artifact/revision"))
                    .is_some_and(|(pin, revision)| hash(pin) != hash(revision))
            })
    }

    /// The configured targets: a chart version, or the ref of each repository.
    pub(super) fn configured(&self, object: &FluxObject) -> Vec<DeliveryRevision> {
        if self
            .chain
            .last()
            .is_some_and(|source| source.reference.kind == "HelmRepository")
        {
            return self.configured_chart(object).into_iter().collect();
        }
        self.chain
            .iter()
            .enumerate()
            .filter_map(|(index, source)| configured_ref(index, source.object.as_ref()?))
            .collect()
    }

    fn configured_chart(&self, object: &FluxObject) -> Option<DeliveryRevision> {
        // The template is what a person wrote. The generated HelmChart copies it.
        let (holder, pointer) = if object.data.pointer("/spec/chart/spec").is_some() {
            (object, "/spec/chart/spec/version")
        } else {
            (self.chain[0].object.as_ref()?, "/spec/version")
        };
        let field = pointer.trim_start_matches('/').replace('/', ".");
        Some(match holder.text(pointer) {
            Some(version) => configured_revision(version, 0, holder.declared(&field)),
            None => configured_revision("*", 0, inferred(holder, &field)),
        })
    }

    pub(super) fn describe(&self, object: &FluxObject) -> Vec<DeliverySource> {
        self.chain
            .iter()
            .enumerate()
            .map(|(index, source)| DeliverySource {
                label: source
                    .object
                    .as_ref()
                    .and_then(label)
                    .unwrap_or_else(|| title(&source.reference)),
                path: (index == 0)
                    .then(|| object.text("/spec/path"))
                    .flatten()
                    .map(str::to_string),
                object: Some(source.reference.clone()),
            })
            .collect()
    }

    /// Why no newer artifact can arrive, the origin first.
    pub(super) fn blockers(&self) -> Vec<DeliveryBlocker> {
        let consumed = self.consumed().map(|source| &source.reference);
        self.chain
            .iter()
            .rev()
            .filter_map(|source| blocker(source, Some(&source.reference) == consumed))
            .collect()
    }
}

fn configured_revision(value: &str, index: usize, evidence: DeliveryEvidence) -> DeliveryRevision {
    DeliveryRevision {
        role: DeliveryRevisionRole::Configured,
        value: value.to_string(),
        source_index: Some(index),
        evidence,
    }
}

/// The ref of a repository, in the order Flux resolves its fields, or what it uses when none is
/// set.
pub(in crate::commands::delivery) fn configured_ref(
    index: usize,
    source: &FluxObject,
) -> Option<DeliveryRevision> {
    let (fields, default): (&[&str], _) = match source.reference.kind.as_str() {
        "GitRepository" => (&["commit", "name", "semver", "tag", "branch"], "master"),
        "OCIRepository" => (&["digest", "semver", "tag"], "latest"),
        _ => return None,
    };
    Some(
        fields
            .iter()
            .find_map(|field| {
                let value = source.text(&format!("/spec/ref/{field}"))?;
                let evidence = source.declared(&format!("spec.ref.{field}"));
                Some(configured_revision(value, index, evidence))
            })
            .unwrap_or_else(|| configured_revision(default, index, inferred(source, "spec.ref"))),
    )
}

fn inferred(object: &FluxObject, field: &str) -> DeliveryEvidence {
    evidence(DeliveryBasis::Inferred, &object.reference, field)
}

/// An OCI `HelmRepository` is only an address. source-controller never reports on it.
fn is_oci_address(object: &FluxObject) -> bool {
    object.reference.kind == "HelmRepository" && object.text("/spec/type") == Some("oci")
}

/// Whether the status has an observed generation. For the two kinds without one, only the
/// conditions say which spec was reconciled.
fn reports_generation(object: &FluxObject) -> bool {
    !matches!(
        object.reference.kind.as_str(),
        "ExternalArtifact" | "ArtifactGenerator"
    )
}

fn label(source: &FluxObject) -> Option<String> {
    match source.reference.kind.as_str() {
        "HelmChart" => source.text("/spec/chart").map(without_credentials),
        "Bucket" => {
            let bucket = source.text("/spec/bucketName")?;
            Some(match source.text("/spec/endpoint") {
                Some(endpoint) => format!("{}/{bucket}", repository(endpoint)),
                None => bucket.to_string(),
            })
        }
        _ => source.text("/spec/url").map(repository),
    }
}

fn blocker(source: &Source, consumed: bool) -> Option<DeliveryBlocker> {
    let blocker = |kind, message, evidence| {
        Some(DeliveryBlocker {
            kind,
            intentional: kind == DeliveryBlockerKind::Suspended,
            message,
            evidence,
            inspect: source.reference.clone(),
            next_eligible_at: None,
        })
    };
    let name = title(&source.reference);
    let Some(object) = &source.object else {
        // Denied and failed reads are gaps. Only a missing source is known to stop delivery.
        return source
            .missing
            .then(|| {
                blocker(
                    DeliveryBlockerKind::Source,
                    format!("{name} does not exist"),
                    vec![source.named_by.clone()],
                )
            })
            .flatten();
    };
    let artifact = object.text("/status/artifact/revision");
    if is_oci_address(object) {
        return None;
    }
    if object.suspended() {
        return blocker(
            DeliveryBlockerKind::Suspended,
            format!("{name} is suspended, so it offers nothing new"),
            vec![object.declared(object.suspended_by())],
        );
    }
    let failed = object
        .condition("Stalled")
        .filter(|stalled| stalled.is("True") && stalled.current)
        .or_else(|| {
            object
                .ready()
                .filter(|ready| ready.is("False") && ready.current)
        });
    if let Some(failed) = failed {
        let mut facts = vec![failed.evidence()];
        let kept = artifact.map_or("It has no artifact".to_string(), |revision| {
            facts.push(object.reported("status.artifact.revision"));
            format!("Its last artifact {revision} is still available")
        });
        return blocker(
            DeliveryBlockerKind::Source,
            format!(
                "{name} is not ready: {}. {kept}",
                failed.text().trim_end_matches('.')
            ),
            facts,
        );
    }
    (consumed && artifact.is_none())
        .then(|| {
            blocker(
                DeliveryBlockerKind::Source,
                format!("{name} has produced no artifact yet"),
                vec![object.reported("status.artifact")],
            )
        })
        .flatten()
}

/// Kind, namespace and name of a source.
pub(super) type SourceKey = (String, String, String);

/// The source `object` consumes, to tell whether two Kustomizations share one.
pub(super) fn source_key(object: &FluxObject) -> Option<SourceKey> {
    let source: &Value = object.data.pointer("/spec/sourceRef")?;
    Some((
        text(source, "/kind")?.to_string(),
        text(source, "/namespace")
            .unwrap_or(object.namespace())
            .to_string(),
        text(source, "/name")?.to_string(),
    ))
}
