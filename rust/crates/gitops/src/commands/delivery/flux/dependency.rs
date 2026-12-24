//! `spec.dependsOn`: which dependency holds a pending change, and what holds that one.
use super::object::{Condition, FluxObject, Reader, text, title};
use super::source::{SourceKey, source_key};
use crate::models::{
    AppError, DeliveryBlocker, DeliveryBlockerKind, DeliveryEvidence, DeliveryGap,
    DeliveryGapReason, DeliveryObjectRef,
};
use futures_util::future::try_join_all;
use serde_json::Value;

/// Dependencies read for one object.
const MAX_DEPENDENCIES: usize = 16;
/// Objects followed from the first blocked dependency to its root.
const MAX_CHAIN: usize = 6;

/// The artifact revision each source offers, `None` for one without a readable artifact. A
/// dependency on the same source must have applied it.
struct Artifacts(Vec<(SourceKey, Option<String>)>);

impl Artifacts {
    /// Reads the source of `object`, once for each source.
    async fn load(
        &mut self,
        reader: &Reader<'_>,
        object: &FluxObject<'_>,
        gaps: &mut Vec<DeliveryGap>,
    ) -> Result<(), AppError> {
        let Some(key) = source_key(object) else {
            return Ok(());
        };
        if self.0.iter().any(|(known, _)| *known == key) {
            return Ok(());
        }
        let (kind, namespace, name) = &key;
        let revision = match reader.get(&reader.reference(kind, namespace, name)).await? {
            Ok(source) => source.text("/status/artifact/revision").map(str::to_string),
            Err(gap) => {
                gaps.push(gap);
                None
            }
        };
        self.0.push((key, revision));
        Ok(())
    }

    /// The artifact that both objects consume, when they share a source.
    fn shared(&self, dependency: &FluxObject, dependent: &FluxObject) -> Option<&str> {
        let key = source_key(dependent)?;
        if source_key(dependency)? != key {
            return None;
        }
        let (_, revision) = self.0.iter().find(|(known, _)| *known == key)?;
        revision.as_deref()
    }
}

/// A dependency that is known to hold the object that names it.
struct Holding {
    reference: DeliveryObjectRef,
    /// What is wrong with it, to follow its name.
    why: String,
    intentional: bool,
    evidence: Vec<DeliveryEvidence>,
    object: Option<FluxObject<'static>>,
}

#[derive(Default)]
pub(super) struct Dependencies {
    pub(super) blockers: Vec<DeliveryBlocker>,
    pub(super) gaps: Vec<DeliveryGap>,
}

/// Checks each dependency of `object` as its controller does, in the same order. `artifact` is
/// the revision that the source of `object` offers.
pub(super) async fn check(
    reader: &Reader<'_>,
    object: &FluxObject<'_>,
    artifact: Option<String>,
) -> Result<Dependencies, AppError> {
    let mut result = Dependencies::default();
    let known = source_key(object).map(|key| (key, artifact));
    let mut artifacts = Artifacts(known.into_iter().collect());
    let holding = holding(reader, object, &artifacts, &mut result.gaps).await?;
    for (index, dependency) in holding.into_iter().enumerate() {
        let blocker = if index == 0 {
            follow(reader, object, dependency, &mut artifacts, &mut result.gaps).await?
        } else {
            let message = format!(
                "Dependency {} {}",
                title(&dependency.reference),
                dependency.why
            );
            blocker(message, dependency)
        };
        result.blockers.push(blocker);
    }
    Ok(result)
}

fn blocker(message: String, holding: Holding) -> DeliveryBlocker {
    DeliveryBlocker {
        kind: DeliveryBlockerKind::Dependency,
        intentional: holding.intentional,
        message,
        evidence: holding.evidence,
        inspect: holding.reference,
        next_eligible_at: None,
    }
}

/// Follows a blocked dependency that itself waits for one, down to the object to fix.
async fn follow(
    reader: &Reader<'_>,
    object: &FluxObject<'_>,
    first: Holding,
    artifacts: &mut Artifacts,
    gaps: &mut Vec<DeliveryGap>,
) -> Result<DeliveryBlocker, AppError> {
    let first_title = title(&first.reference);
    let first_reference = first.reference.clone();
    let mut visited = vec![title(&object.reference), first_title.clone()];
    let mut evidence = first.evidence.clone();
    let mut root = first;
    // A dependency on itself is a cycle of one.
    let mut cycle = visited[0] == visited[1];
    while !cycle {
        let Some(waiting) = root.object.as_ref().filter(|object| waits(object)) else {
            break;
        };
        if visited.len() > MAX_CHAIN {
            gaps.push(DeliveryGap {
                reason: DeliveryGapReason::Truncated,
                message: format!(
                    "Followed {MAX_CHAIN} blocked dependencies. {} waits for more.",
                    waiting.title()
                ),
                object: Some(waiting.reference.clone()),
            });
            break;
        }
        artifacts.load(reader, waiting, gaps).await?;
        let Some(next) = holding(reader, waiting, artifacts, gaps)
            .await?
            .into_iter()
            .next()
        else {
            break;
        };
        let name = title(&next.reference);
        evidence.extend(next.evidence.iter().cloned());
        cycle = visited.contains(&name);
        visited.push(name);
        if !cycle {
            root = next;
        }
    }
    let (message, inspect, intentional) = if cycle {
        (
            format!(
                "The dependencies form a cycle, so none can start: {}",
                visited.join(" waits for ")
            ),
            first_reference,
            false,
        )
    } else if visited.len() > 2 {
        let through = visited[1..].join(" waits for ");
        (
            format!("Dependency {through}, which {}", root.why),
            root.reference,
            root.intentional,
        )
    } else {
        (
            format!("Dependency {first_title} {}", root.why),
            root.reference,
            root.intentional,
        )
    };
    Ok(DeliveryBlocker {
        kind: DeliveryBlockerKind::Dependency,
        intentional,
        message,
        evidence,
        inspect,
        next_eligible_at: None,
    })
}

/// Whether an object's own controller reports it waits for a dependency.
fn waits(object: &FluxObject) -> bool {
    report(object).is_some()
}

/// The controller's current report that a dependency of `object` is not ready. The last report of
/// a suspended object is about the dependencies as they were.
fn report<'a>(object: &'a FluxObject) -> Option<Condition<'a>> {
    object
        .ready()
        .filter(|_| !object.suspended())
        .filter(|ready| ready.is("False") && ready.current && ready.reason == "DependencyNotReady")
}

/// The dependencies known to hold `object`, in the order it names them.
async fn holding(
    reader: &Reader<'_>,
    object: &FluxObject<'_>,
    artifacts: &Artifacts,
    gaps: &mut Vec<DeliveryGap>,
) -> Result<Vec<Holding>, AppError> {
    let entries = object
        .data
        .pointer("/spec/dependsOn")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    if entries.len() > MAX_DEPENDENCIES {
        gaps.push(DeliveryGap {
            reason: DeliveryGapReason::Truncated,
            message: format!(
                "Read {MAX_DEPENDENCIES} of {} dependencies of {}. The rest are unverified.",
                entries.len(),
                object.title()
            ),
            object: Some(object.reference.clone()),
        });
    }
    let references: Vec<_> = entries
        .iter()
        .take(MAX_DEPENDENCIES)
        .enumerate()
        .filter_map(|(index, entry)| {
            let reference = reader.reference(
                &object.reference.kind,
                text(entry, "/namespace").unwrap_or(object.namespace()),
                text(entry, "/name")?,
            );
            Some((index, entry, reference))
        })
        .collect();
    let reads = try_join_all(
        references
            .iter()
            .map(|(_, _, reference)| reader.get(reference)),
    )
    .await?;
    let report = report(object);
    let mut result = Vec::new();
    for ((index, entry, reference), read) in references.into_iter().zip(reads) {
        let field = format!("spec.dependsOn[{index}]");
        // Both controllers quote the dependency they wait for as 'namespace/name'.
        let named = report.as_ref().filter(|report| {
            report.message.contains(&format!(
                "'{}/{}'",
                reference.namespace.as_deref().unwrap_or_default(),
                reference.name
            ))
        });
        let mut evidence = vec![object.declared(&field)];
        evidence.extend(named.map(Condition::evidence));
        let has_expression = text(entry, "/readyExpr").is_some();
        let dependency = match read {
            Ok(dependency) => dependency,
            Err(gap) => {
                let why = if gap.reason == DeliveryGapReason::Missing {
                    "does not exist".to_string()
                } else {
                    gaps.push(gap);
                    if named.is_none() {
                        continue;
                    }
                    "could not be read here. Flux reports it is not ready".to_string()
                };
                result.push(Holding {
                    reference,
                    why,
                    intentional: false,
                    evidence,
                    object: None,
                });
                continue;
            }
        };
        let (why, intentional) = if has_expression {
            // Flux replaces its own check with the expression, or adds the expression to it, so the
            // conditions alone prove nothing either way.
            if named.is_none() {
                gaps.push(DeliveryGap {
                    reason: DeliveryGapReason::NotReported,
                    message: format!(
                        "KubeCove did not evaluate {field}.readyExpr for {}. Whether it holds the change is unverified.",
                        dependency.title()
                    ),
                    object: Some(dependency.reference.clone()),
                });
                continue;
            }
            evidence.push(object.declared(&format!("{field}.readyExpr")));
            ("is not ready, as Flux reports".to_string(), false)
        } else {
            let Some(found) = not_ready(&dependency, object, artifacts) else {
                continue;
            };
            evidence.extend(found.evidence);
            (found.why, found.intentional)
        };
        result.push(Holding {
            reference: dependency.reference.clone(),
            why,
            intentional,
            evidence,
            object: Some(dependency),
        });
    }
    Ok(result)
}

struct NotReady {
    why: String,
    intentional: bool,
    evidence: Vec<DeliveryEvidence>,
}

/// The built-in readiness check of both controllers.
fn not_ready(
    dependency: &FluxObject,
    dependent: &FluxObject,
    artifacts: &Artifacts,
) -> Option<NotReady> {
    let ready = dependency.ready();
    let (why, evidence) = if dependency.generation_observed() {
        match ready {
            None => (
                "reports no Ready condition".to_string(),
                vec![dependency.reported("status.conditions")],
            ),
            Some(ready) if !ready.is("True") => (
                format!("is not ready: {}", ready.text()),
                vec![ready.evidence()],
            ),
            Some(_) => {
                // Only Kustomizations compare revisions, and only on a shared source.
                let artifact = artifacts.shared(dependency, dependent)?;
                if dependency.text("/status/lastAppliedRevision") == Some(artifact) {
                    return None;
                }
                (
                    format!("has not applied {artifact}"),
                    vec![dependency.reported("status.lastAppliedRevision")],
                )
            }
        }
    } else {
        let failed = ready.filter(|ready| ready.is("False") && ready.current);
        match failed {
            Some(ready) => (
                format!("is not ready: {}", ready.text()),
                vec![
                    ready.evidence(),
                    dependency.reported("status.observedGeneration"),
                ],
            ),
            None => (
                "has not reconciled its latest spec".to_string(),
                vec![dependency.reported("status.observedGeneration")],
            ),
        }
    };
    if !dependency.suspended() {
        return Some(NotReady {
            why,
            intentional: false,
            evidence,
        });
    }
    let mut facts = vec![dependency.declared("spec.suspend")];
    facts.extend(evidence);
    Some(NotReady {
        why: format!("is suspended and {why}"),
        intentional: true,
        evidence: facts,
    })
}
