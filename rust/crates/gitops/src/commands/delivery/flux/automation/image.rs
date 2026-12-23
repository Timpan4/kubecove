//! `ImageRepository`, `ImagePolicy`, `ImageUpdateAutomation` and the Git source they feed.
use super::pods::{self, PodRead, parse_image};
use super::steps::{
    Evidence, Found, assess, checkout_branch, conclude, previous_of, push_branch, selection_of,
    short, tracked_branch,
};
use super::{FluxObject, Reader, fact, interprets, refused, traced, unread};
use crate::commands::delivery::flux::object::without_credentials;
use crate::models::{
    AppError, DeliveryEvidence, DeliveryGap, DeliveryGapReason, DeliveryStatusFact,
    FluxAutomationTrace, FluxImagePath, FluxTraceObject, FluxTraceRole,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;
use kube::Client;
use kube::core::{Selector, SelectorExt};
use serde_json::Value;
use std::sync::Arc;

/// Pairs of policy and automation shown for one object.
const MAX_PATHS: usize = 8;
const MAX_SHOWN_PODS: usize = 20;

/// One path to follow. Either side is absent when nothing was found for it.
type PolicyAndAutomation = (
    Option<Arc<FluxObject<'static>>>,
    Option<Arc<FluxObject<'static>>>,
);

pub(super) async fn follow(
    client: &Client,
    reader: &Reader<'_>,
    opened: FluxObject<'static>,
    trace: &mut FluxAutomationTrace,
) -> Result<(), AppError> {
    let namespace = opened.namespace().to_string();
    let opened = Arc::new(opened);
    let title = opened.title();
    let kind = opened.reference.kind.clone();
    let (policies, automations) = match kind.as_str() {
        "ImagePolicy" => (
            Listed::only(&opened),
            list(reader, "ImageUpdateAutomation", &namespace, trace).await?,
        ),
        "ImageUpdateAutomation" => (
            list(reader, "ImagePolicy", &namespace, trace).await?,
            Listed::only(&opened),
        ),
        _ => {
            let mut policies = list(reader, "ImagePolicy", &namespace, trace).await?;
            policies.objects.retain(|policy| {
                policy.text("/spec/imageRepositoryRef/name") == Some(&opened.reference.name)
                    && policy
                        .text("/spec/imageRepositoryRef/namespace")
                        .unwrap_or(&namespace)
                        == namespace
            });
            trace.notes.push(format!(
                "Only the ImagePolicies in {namespace} were read. A policy in another namespace can use this repository too."
            ));
            (
                policies,
                list(reader, "ImageUpdateAutomation", &namespace, trace).await?,
            )
        }
    };

    let mut covers: Vec<(Arc<FluxObject<'static>>, Option<Selector>)> = Vec::new();
    for automation in &automations.objects {
        let selector = selector(automation);
        if selector.is_none() {
            trace.gaps.push(unread(
                DeliveryGapReason::NotReported,
                format!(
                    "The policySelector of {} is not valid, so the policies it covers are unknown.",
                    automation.title()
                ),
                &automation.reference,
            ));
        }
        covers.push((automation.clone(), selector));
    }
    let selectors_known = covers.iter().all(|(_, selector)| selector.is_some());

    let mut pairs: Vec<PolicyAndAutomation> = Vec::new();
    for policy in &policies.objects {
        let labels = policy.metadata.labels.clone().unwrap_or_default();
        let matching: Vec<_> = covers
            .iter()
            .filter(|(_, selector)| {
                selector
                    .as_ref()
                    .is_some_and(|selector| selector.matches(&labels))
            })
            .map(|(automation, _)| (Some(policy.clone()), Some(automation.clone())))
            .collect();
        // An opened automation shows only the policies it covers.
        if matching.is_empty() && kind != "ImageUpdateAutomation" {
            pairs.push((Some(policy.clone()), None));
        }
        pairs.extend(matching);
    }
    if pairs.is_empty() {
        pairs.push((
            None,
            (kind == "ImageUpdateAutomation").then(|| opened.clone()),
        ));
    }
    if pairs.len() > MAX_PATHS {
        trace.gaps.push(unread(
            DeliveryGapReason::Truncated,
            format!(
                "Followed {MAX_PATHS} of {} image paths. Open an ImagePolicy to see its own.",
                pairs.len()
            ),
            &opened.reference,
        ));
        pairs.truncate(MAX_PATHS);
    }

    let live = if pairs.iter().any(|(policy, _)| {
        policy
            .as_ref()
            .is_some_and(|policy| selection_of(policy).is_some())
    }) {
        pods::read(client, &trace.cluster, &namespace, &mut trace.gaps).await?
    } else {
        PodRead::unread()
    };
    let mut lookup = Lookup {
        reader,
        known: vec![(title.clone(), Some(opened.clone()))],
    };
    for (policy, automation) in pairs {
        let repository = match &policy {
            Some(policy) => {
                let name = policy.text("/spec/imageRepositoryRef/name");
                let namespace = policy
                    .text("/spec/imageRepositoryRef/namespace")
                    .unwrap_or(&namespace);
                lookup
                    .follow(policy, "ImageRepository", namespace, name, &mut trace.gaps)
                    .await?
            }
            None => (kind == "ImageRepository").then(|| opened.clone()),
        };
        let source = match &automation {
            Some(automation) => {
                let kind = automation
                    .text("/spec/sourceRef/kind")
                    .unwrap_or("GitRepository");
                let name = automation.text("/spec/sourceRef/name");
                let namespace = automation
                    .text("/spec/sourceRef/namespace")
                    .unwrap_or(&namespace);
                lookup
                    .follow(automation, kind, namespace, name, &mut trace.gaps)
                    .await?
            }
            None => None,
        };
        let found = Evidence {
            policy: match &policy {
                Some(policy) => Found::One(policy),
                None if policies.not_installed => {
                    Found::None("ImagePolicy is not installed in this cluster.".into())
                }
                None if !policies.complete || !selectors_known => Found::Unknown,
                None => Found::None(format!(
                    "No ImagePolicy in {namespace} {} {title}.",
                    if kind == "ImageUpdateAutomation" {
                        "is covered by"
                    } else {
                        "uses"
                    }
                )),
            },
            repository: repository.as_deref(),
            automation: match &automation {
                Some(automation) => Found::One(automation),
                None if automations.not_installed => {
                    Found::None("ImageUpdateAutomation is not installed in this cluster.".into())
                }
                None if !automations.complete || !selectors_known => Found::Unknown,
                None => Found::None(format!(
                    "No ImageUpdateAutomation in {namespace} covers this policy."
                )),
            },
            source: source.as_deref(),
            pods: &live,
        };
        trace.image_paths.push(path(
            &found,
            repository.as_deref(),
            policy.as_deref(),
            automation.as_deref(),
            source.as_deref(),
        ));
    }
    trace.notes.push(
        "Flux does not report which files or workloads an automation updates. The Pods listed here only use the same image name.".into(),
    );
    Ok(())
}

fn path(
    found: &Evidence<'_>,
    repository: Option<&FluxObject>,
    policy: Option<&FluxObject>,
    automation: Option<&FluxObject>,
    source: Option<&FluxObject>,
) -> FluxImagePath {
    let steps = assess(found);
    let (first_missing, summary) = conclude(&steps);
    let mut pods = policy
        .and_then(selection_of)
        .map_or_default(|(selected, _)| found.pods.using(&parse_image(&selected.name).name));
    let pods_omitted = pods.len().saturating_sub(MAX_SHOWN_PODS);
    pods.truncate(MAX_SHOWN_PODS);
    FluxImagePath {
        summary,
        steps,
        first_missing,
        objects: [
            repository.map(repository_object),
            policy.map(policy_object),
            automation.map(|automation| automation_object(automation, source)),
            source.map(source_object),
        ]
        .into_iter()
        .flatten()
        .collect(),
        pods,
        pods_omitted,
    }
}

struct Listed {
    objects: Vec<Arc<FluxObject<'static>>>,
    complete: bool,
    not_installed: bool,
}

impl Listed {
    fn only(object: &Arc<FluxObject<'static>>) -> Self {
        Self {
            objects: vec![object.clone()],
            complete: true,
            not_installed: false,
        }
    }
}

async fn list(
    reader: &Reader<'_>,
    kind: &str,
    namespace: &str,
    trace: &mut FluxAutomationTrace,
) -> Result<Listed, AppError> {
    let mut listed = Listed {
        objects: Vec::new(),
        complete: false,
        not_installed: false,
    };
    let all = reader.reference(kind, namespace, "*");
    match &all.api_version {
        None if !reader.hides(kind) => {
            listed.not_installed = true;
            trace.gaps.push(unread(
                DeliveryGapReason::Unavailable,
                format!("{kind} is not installed in this cluster."),
                &all,
            ));
            return Ok(listed);
        }
        Some(version) if !interprets(kind, version) => {
            trace.gaps.push(unread(
                DeliveryGapReason::Unavailable,
                format!("KubeCove does not interpret {kind} at {version}."),
                &all,
            ));
            return Ok(listed);
        }
        _ => {}
    }
    match reader.list(kind, namespace, None).await? {
        Ok((objects, truncated)) => {
            if truncated {
                trace.gaps.push(unread(
                    DeliveryGapReason::Truncated,
                    format!(
                        "Only the first {} {kind} objects in {namespace} were read.",
                        objects.len()
                    ),
                    &all,
                ));
            }
            listed.complete = !truncated;
            listed.objects = objects.into_iter().map(Arc::new).collect();
        }
        Err(gap) => trace.gaps.push(gap),
    }
    Ok(listed)
}

/// Objects already read for this trace, so paths that share one read it once.
struct Lookup<'a> {
    reader: &'a Reader<'a>,
    known: Vec<(String, Option<Arc<FluxObject<'static>>>)>,
}

impl Lookup<'_> {
    async fn follow(
        &mut self,
        from: &FluxObject<'_>,
        kind: &str,
        namespace: &str,
        name: Option<&str>,
        gaps: &mut Vec<DeliveryGap>,
    ) -> Result<Option<Arc<FluxObject<'static>>>, AppError> {
        let Some(name) = name else {
            return Ok(None);
        };
        let reference = self.reader.reference(kind, namespace, name);
        // The controller's refusal stands, even when the user could read the object.
        if namespace != from.namespace() && refused(from) {
            gaps.push(unread(
                DeliveryGapReason::Denied,
                format!(
                    "Flux refuses the reference from {} to {kind} {namespace}/{name} in another namespace.",
                    from.title()
                ),
                &reference,
            ));
            return Ok(None);
        }
        let title = super::super::object::title(&reference);
        if let Some((_, known)) = self.known.iter().find(|(known, _)| *known == title) {
            return Ok(known.clone());
        }
        let version = reference.api_version.as_deref();
        let read = if kind.starts_with("Image") && version.is_some_and(|v| !interprets(kind, v)) {
            Err(unread(
                DeliveryGapReason::Unavailable,
                format!(
                    "KubeCove does not interpret {kind} at {}.",
                    version.unwrap_or_default()
                ),
                &reference,
            ))
        } else {
            self.reader.get(&reference).await?
        };
        let object = match read {
            Ok(object) => Some(Arc::new(object)),
            Err(gap) => {
                gaps.push(gap);
                None
            }
        };
        self.known.push((title, object.clone()));
        Ok(object)
    }
}

/// The policies an automation covers. No selector covers every policy in its namespace.
fn selector(automation: &FluxObject) -> Option<Selector> {
    match automation.data.pointer("/spec/policySelector") {
        None | Some(Value::Null) => Some(Selector::default()),
        Some(value) => serde_json::from_value::<LabelSelector>(value.clone())
            .ok()?
            .try_into()
            .ok(),
    }
}

fn at(evidence: DeliveryEvidence, time: Option<&str>) -> DeliveryEvidence {
    DeliveryEvidence {
        recorded_at: time.map(str::to_string),
        ..evidence
    }
}

fn repository_object(repository: &FluxObject) -> FluxTraceObject {
    let mut facts = Vec::new();
    if let Some(image) = repository.text("/spec/image") {
        facts.push(fact(
            "Image",
            without_credentials(image),
            repository.declared("spec.image"),
        ));
    }
    let tags = repository
        .data
        .pointer("/status/lastScanResult/tagCount")
        .and_then(Value::as_i64);
    facts.push(fact(
        "Last scan",
        tags.map_or("Not reported".to_string(), |count| match count {
            1 => "1 tag".to_string(),
            count => format!("{count} tags"),
        }),
        at(
            repository.reported("status.lastScanResult"),
            repository.text("/status/lastScanResult/scanTime"),
        ),
    ));
    traced(FluxTraceRole::Repository, repository, facts)
}

fn rule(policy: &FluxObject) -> Option<String> {
    [
        ("semver", "range", "SemVer"),
        ("alphabetical", "order", "Alphabetical"),
        ("numerical", "order", "Numerical"),
    ]
    .into_iter()
    .find_map(|(kind, field, label)| {
        let rule = policy.data.pointer(&format!("/spec/policy/{kind}"))?;
        // Flux sorts ascending when the order is left out.
        let value = rule[field].as_str().unwrap_or("asc");
        Some(format!("{label} {value}"))
    })
}

fn policy_object(policy: &FluxObject) -> FluxTraceObject {
    let mut facts = Vec::new();
    if let Some(rule) = rule(policy) {
        facts.push(DeliveryStatusFact {
            message: policy
                .text("/spec/filterTags/pattern")
                .map(|pattern| format!("Only tags that match {pattern}")),
            ..fact("Rule", rule, policy.declared("spec.policy"))
        });
    }
    match selection_of(policy) {
        Some((selected, field)) => facts.push(DeliveryStatusFact {
            message: selected.digest,
            ..fact("Selected tag", selected.tag, policy.reported(field))
        }),
        None => facts.push(fact(
            "Selected tag",
            "None",
            policy.reported("status.latestRef"),
        )),
    }
    if let Some((previous, field)) = previous_of(policy) {
        facts.push(DeliveryStatusFact {
            message: previous.digest,
            ..fact("Previous tag", previous.tag, policy.reported(field))
        });
    }
    traced(FluxTraceRole::Policy, policy, facts)
}

fn automation_object(automation: &FluxObject, source: Option<&FluxObject>) -> FluxTraceObject {
    let mut facts = Vec::new();
    if let Some(branch) = checkout_branch(automation, source) {
        facts.push(fact("Reads branch", branch.name, branch.evidence));
    }
    if let Some(branch) = push_branch(automation, source) {
        facts.push(fact("Pushes to", branch.name, branch.evidence));
    }
    if let Some(refspec) = automation.text("/spec/git/push/refspec") {
        facts.push(fact(
            "Push refspec",
            refspec,
            automation.declared("spec.git.push.refspec"),
        ));
    }
    let last_run = automation.text("/status/lastAutomationRunTime");
    facts.push(fact(
        "Last run",
        last_run.map_or("Not reported", |_| "Completed"),
        at(
            automation.reported("status.lastAutomationRunTime"),
            last_run,
        ),
    ));
    facts.push(fact(
        "Last pushed commit",
        automation
            .text("/status/lastPushCommit")
            .map_or("None", short),
        at(
            automation.reported("status.lastPushCommit"),
            automation.text("/status/lastPushTime"),
        ),
    ));
    traced(FluxTraceRole::Automation, automation, facts)
}

fn source_object(source: &FluxObject) -> FluxTraceObject {
    let mut facts = Vec::new();
    if let Some(branch) =
        tracked_branch(source).filter(|_| source.reference.kind == "GitRepository")
    {
        facts.push(fact("Follows branch", branch.name, branch.evidence));
    }
    facts.push(fact(
        "Artifact revision",
        source
            .text("/status/artifact/revision")
            .unwrap_or("Not reported"),
        at(
            source.reported("status.artifact.revision"),
            source.text("/status/artifact/lastUpdateTime"),
        ),
    ));
    traced(FluxTraceRole::Source, source, facts)
}
