//! Follows the links from a source to its consumers and compares revisions along the way.
use super::node::{Key, Location, Node, key};
use crate::models::{
    DeliveryBasis, DeliveryEvidence, DeliveryGap, DeliveryGapReason, DeliveryObjectRef,
    DeliveryRevision, SourceConsumer, SourceConsumers, SourceOrigin, SourceRevisionState,
};
use std::collections::{HashMap, VecDeque};

/// Steps followed from the source. A generator that feeds a generator takes four.
pub(super) const MAX_DEPTH: usize = 5;
/// Consumers returned. The total is still counted.
pub(super) const MAX_CONSUMERS: usize = 200;

/// A consumer with its place in the tree.
struct Placed {
    consumer: SourceConsumer,
    /// `None` for a direct consumer.
    parent: Option<usize>,
    /// The revision its own consumers are compared with.
    offers: Option<DeliveryRevision>,
    /// What its own consumers can have at most. A generator cannot tell for itself, so it passes on
    /// the state it was reached with.
    passes: SourceRevisionState,
    /// Path of the source it was matched to, if that one has a path.
    source_path: Option<String>,
}

/// One context: its objects by name, and who refers to each of them.
struct Index<'a> {
    nodes: &'a [Node],
    names: HashMap<Key, usize>,
    /// The nodes that refer to an object, each with the position of that input.
    users: HashMap<&'a Key, Vec<(usize, usize)>>,
    placed: HashMap<usize, usize>,
}

impl<'a> Index<'a> {
    fn new(nodes: &'a [Node]) -> Self {
        let mut users: HashMap<&Key, Vec<_>> = HashMap::new();
        for (index, node) in nodes.iter().enumerate() {
            for (position, input) in node.inputs.iter().enumerate() {
                users.entry(&input.key).or_default().push((index, position));
            }
        }
        Self {
            nodes,
            names: nodes
                .iter()
                .enumerate()
                .map(|(index, node)| (key(&node.object), index))
                .collect(),
            users,
            placed: HashMap::new(),
        }
    }

    /// Whether the input at `position` is not how a release takes its chart. It reaches its
    /// repository through the chart generated for it, when that was read. A chart still made from
    /// another repository than the template names is of an earlier template.
    fn bypassed(&self, node: &Node, position: usize) -> bool {
        let [generated, template] = node.inputs.as_slice() else {
            return false;
        };
        if node.object.kind != "HelmRelease" {
            return false;
        }
        let Some(chart) = self.names.get(&generated.key) else {
            return false;
        };
        let current = self.nodes[*chart]
            .inputs
            .iter()
            .any(|input| input.key == template.key);
        // The generated chart comes first.
        current == (position == 1)
    }
}

/// Where the walk stands: the source itself, or a placed consumer.
struct Step<'a> {
    object: &'a DeliveryObjectRef,
    placed: Option<usize>,
    depth: usize,
    /// The revision that what follows is compared with.
    offers: Option<DeliveryRevision>,
}

/// Fills the consumers of `found` from the objects of each context, the source's own first.
/// Returns how many contexts have a consumer.
pub(super) fn follow(
    found: &mut SourceConsumers,
    source: Option<&Node>,
    clusters: &[Vec<Node>],
) -> usize {
    let target = found.source.clone();
    let mut placed: Vec<Placed> = Vec::new();
    let mut cut = false;
    let mut contexts = 0;
    for (cluster, nodes) in clusters.iter().enumerate() {
        let mut index = Index::new(nodes);
        let own = cluster == 0;
        let this = own
            .then(|| index.names.get(&key(&target)).copied())
            .flatten();
        let before = placed.len();
        // Every direct consumer is placed before any chain is followed. An exact reference to the
        // source says more than an equal address, so it goes first.
        let mut queue = VecDeque::new();
        if own {
            let start = Step {
                object: &target,
                placed: None,
                depth: 0,
                offers: source.and_then(|source| source.offers.clone()),
            };
            cut |= expand(&mut index, &start, this, &mut placed, &mut queue);
        }
        for (position, node) in nodes.iter().enumerate() {
            if Some(position) == this || index.placed.contains_key(&position) {
                continue;
            }
            let Some(direct) = source.and_then(|source| matched(source, node)) else {
                continue;
            };
            let start = place(&mut index, position, direct, &mut placed);
            queue.push_back(Step {
                object: &node.object,
                placed: Some(start),
                depth: 1,
                offers: node.offers.clone(),
            });
        }
        while let Some(step) = queue.pop_front() {
            cut |= expand(&mut index, &step, this, &mut placed, &mut queue);
        }
        if let Some(source) = source {
            generated(&mut index, source, own, this, &mut placed);
        }
        contexts += usize::from(placed.len() > before);
    }
    if cut {
        found.gaps.push(DeliveryGap {
            reason: DeliveryGapReason::Truncated,
            message: format!(
                "Chains were followed for {MAX_DEPTH} steps. Consumers further away are not listed."
            ),
            object: None,
        });
    }
    found.total = placed.len();
    if found.total > MAX_CONSUMERS {
        found.gaps.push(DeliveryGap {
            reason: DeliveryGapReason::Truncated,
            message: format!(
                "Only the first {MAX_CONSUMERS} of {} consumers are listed.",
                found.total
            ),
            object: None,
        });
    }
    found.consumers = in_order(placed);
    contexts
}

fn place(index: &mut Index<'_>, node: usize, consumer: Placed, placed: &mut Vec<Placed>) -> usize {
    index.placed.insert(node, placed.len());
    placed.push(consumer);
    placed.len() - 1
}

/// Places what refers to the object at `step` and queues it, so each consumer keeps its shortest
/// chain. `true` when the depth limit left some out.
fn expand<'a>(
    index: &mut Index<'a>,
    step: &Step<'_>,
    this: Option<usize>,
    placed: &mut Vec<Placed>,
    queue: &mut VecDeque<Step<'a>>,
) -> bool {
    let nodes = index.nodes;
    let mut cut = false;
    let users = index.users.get(&key(step.object)).cloned();
    for (user, position) in users.unwrap_or_default() {
        let node = &nodes[user];
        if Some(user) == this || index.placed.contains_key(&user) || index.bypassed(node, position)
        {
            continue;
        }
        if step.depth == MAX_DEPTH {
            cut = true;
            continue;
        }
        let parent = step.placed.map(|parent| &placed[parent]);
        let consumer = referring(node, position, step, parent);
        let offers = consumer.offers.clone();
        let next = place(index, user, consumer, placed);
        queue.push_back(Step {
            object: &node.object,
            placed: Some(next),
            depth: step.depth + 1,
            offers,
        });
    }
    cut
}

/// A consumer that names the object at `step`.
fn referring(node: &Node, position: usize, step: &Step<'_>, parent: Option<&Placed>) -> Placed {
    let offers = step.offers.as_ref();
    let input = &node.inputs[position];
    let inferred = parent.is_some_and(|parent| parent.consumer.basis == DeliveryBasis::Inferred);
    let mut applied = input.received.clone().or_else(|| node.applied.clone());
    let mut own_offers = node.offers.clone();
    let (state, remark) = match node.object.kind.as_str() {
        // It reports one digest for all its sources, so its artifacts are compared with what it
        // was offered.
        "ArtifactGenerator" => {
            own_offers = offers.cloned();
            applied = None;
            (
                SourceRevisionState::Unknown,
                Some("It reports one digest for all its sources together.".to_string()),
            )
        }
        "ExternalArtifact" => {
            let copied = offers
                .zip(node.offers.as_ref())
                .is_some_and(|(input, own)| same(&input.value, &own.value) == Some(true));
            if copied {
                inherit(parent, SourceRevisionState::Has, None)
            } else {
                (
                    SourceRevisionState::Unknown,
                    Some("Its revision does not name the source's.".to_string()),
                )
            }
        }
        _ => {
            let (state, remark) = compare(step.object, input.received.as_ref(), offers, node.doubt);
            inherit(parent, state, remark)
        }
    };
    let passes = if node.object.kind == "ArtifactGenerator" {
        parent.map_or(SourceRevisionState::Has, |parent| parent.passes)
    } else {
        state
    };
    let source_path = parent.and_then(|parent| parent.source_path.clone());
    let differs = parent
        .and_then(|parent| parent.consumer.differs.clone())
        .or_else(|| {
            (node.object.kind == "Kustomization")
                .then(|| different_path(source_path.as_deref()?, node.path.as_deref()?))
                .flatten()
        });
    Placed {
        consumer: SourceConsumer {
            provider: node.provider,
            object: node.object.clone(),
            via: step.object.clone(),
            depth: step.depth + 1,
            basis: if inferred {
                DeliveryBasis::Inferred
            } else {
                input.links[0].basis
            },
            links: input.links.clone(),
            repository: None,
            differs,
            generated_by: None,
            applied,
            revision_state: state,
            revision_note: remark,
        },
        parent: step.placed,
        offers: own_offers,
        passes,
        source_path,
    }
}

/// A consumer can only have what the one before it has.
fn inherit(
    parent: Option<&Placed>,
    state: SourceRevisionState,
    note: Option<String>,
) -> (SourceRevisionState, Option<String>) {
    let Some(parent) = parent else {
        return (state, note);
    };
    let name = title(&parent.consumer.object);
    match parent.passes {
        SourceRevisionState::Has => (state, note),
        SourceRevisionState::Lacks => (
            SourceRevisionState::Lacks,
            Some(format!("{name} does not have it yet.")),
        ),
        SourceRevisionState::Unknown => (
            SourceRevisionState::Unknown,
            Some(format!("It cannot be told for {name}.")),
        ),
    }
}

fn title(object: &DeliveryObjectRef) -> String {
    match &object.namespace {
        Some(namespace) => format!("{} {namespace}/{}", object.kind, object.name),
        None => format!("{} {}", object.kind, object.name),
    }
}

fn compare(
    source: &DeliveryObjectRef,
    applied: Option<&DeliveryRevision>,
    available: Option<&DeliveryRevision>,
    doubt: Option<&str>,
) -> (SourceRevisionState, Option<String>) {
    let unknown = |note: String| (SourceRevisionState::Unknown, Some(note));
    let Some(available) = available else {
        return unknown(format!("{} reports no available revision.", title(source)));
    };
    let Some(applied) = applied else {
        return unknown(
            doubt
                .unwrap_or("It reports no revision of this source.")
                .into(),
        );
    };
    match (same(&applied.value, &available.value), doubt) {
        // Another source can have the same version, but not the same digest.
        (Some(true), Some(doubt)) if digest(&available.value).is_none() => unknown(doubt.into()),
        (Some(true), _) => (SourceRevisionState::Has, None),
        (Some(false), _) => (SourceRevisionState::Lacks, doubt.map(str::to_string)),
        (None, _) => {
            unknown("The two revisions are written in forms that cannot be compared.".into())
        }
    }
}

/// Whether two revisions name the same content. Flux writes `main@sha1:<commit>` where Argo CD
/// writes `<commit>`, so the digests decide when both have one.
fn same(left: &str, right: &str) -> Option<bool> {
    if left == right {
        return Some(true);
    }
    match (digest(left), digest(right)) {
        // A shortened or differently hashed digest settles nothing.
        (Some(left), Some(right)) => {
            (left.len() == right.len()).then(|| left.eq_ignore_ascii_case(right))
        }
        (None, None) => Some(false),
        _ => None,
    }
}

/// The hash in `main@sha1:<hash>`, `sha256:<hash>`, `main/<hash>` or `<hash>`.
fn digest(revision: &str) -> Option<&str> {
    let hash = revision.rsplit(['@', ':', '/']).next().unwrap_or_default();
    (hash.len() >= 40 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(hash)
}

/// The place where `node` names a repository of the source, or `None`. A place that follows the
/// same path and revision wins over one that does not.
fn matched(source: &Node, node: &Node) -> Option<Placed> {
    let mut best: Option<((bool, bool), &Location, &Location)> = None;
    let mut links: Vec<DeliveryEvidence> = Vec::new();
    for location in &node.locations {
        let Some(repository) = &location.repository else {
            continue;
        };
        for origin in &source.locations {
            if origin.repository.as_ref() != Some(repository) {
                continue;
            }
            if !links.contains(&location.link) {
                links.push(location.link.clone());
            }
            // The chart counts first, because its version says nothing about another chart.
            let rank = (
                other_chart(&origin.origin, &location.origin).is_some(),
                differs(&origin.origin, &location.origin).is_some(),
            );
            if best.as_ref().is_none_or(|(known, ..)| rank < *known) {
                best = Some((rank, origin, location));
            }
        }
    }
    let (_, origin, location) = best?;
    let position = links.iter().position(|link| *link == location.link)?;
    links.swap(0, position);
    let (state, remark) = if node.object.kind == "ApplicationSet" {
        (
            SourceRevisionState::Unknown,
            Some("An ApplicationSet reports no revision. See its Applications.".into()),
        )
    } else if let Some(chart) = other_chart(&origin.origin, &location.origin) {
        (
            SourceRevisionState::Unknown,
            Some(format!(
                "Its revision is a version of chart {chart}, so the two cannot be compared."
            )),
        )
    } else {
        compare(
            &source.object,
            location.applied.as_ref(),
            origin.origin.available.as_ref(),
            node.doubt,
        )
    };
    Some(Placed {
        consumer: SourceConsumer {
            provider: node.provider,
            object: node.object.clone(),
            via: source.object.clone(),
            depth: 1,
            basis: DeliveryBasis::Inferred,
            links,
            repository: location
                .repository
                .as_ref()
                .map(|repository| repository.display().to_string()),
            differs: differs(&origin.origin, &location.origin),
            generated_by: node.owner.as_ref().map(|owner| owner.object.clone()),
            applied: location
                .applied
                .clone()
                .or_else(|| node.applied.clone().filter(|_| node.doubt.is_some())),
            revision_state: state,
            revision_note: remark,
        },
        parent: None,
        offers: node.offers.clone(),
        passes: state,
        source_path: origin.origin.path.clone(),
    })
}

/// The chart of `consumer` when both name one and they differ.
fn other_chart<'a>(source: &SourceOrigin, consumer: &'a SourceOrigin) -> Option<&'a str> {
    let used = consumer.chart.as_deref()?;
    (source.chart.as_deref()? != used).then_some(used)
}

/// How two uses of one repository differ, when both say what they follow.
fn differs(source: &SourceOrigin, consumer: &SourceOrigin) -> Option<String> {
    let mut parts = Vec::new();
    if let (Some(wanted), Some(used)) = (&source.chart, other_chart(source, consumer)) {
        parts.push(format!("Uses chart {used}, not {wanted}."));
    }
    if let (Some(wanted), Some(used)) = (&source.configured, &consumer.configured) {
        let (wanted, used) = (reference(&wanted.value), reference(&used.value));
        // Only the server knows which branch HEAD is.
        if wanted != used && wanted != "HEAD" && used != "HEAD" {
            parts.push(format!("Follows {used}, not {wanted}."));
        }
    }
    if let (Some(wanted), Some(used)) = (&source.path, &consumer.path) {
        parts.extend(different_path(wanted, used));
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

fn reference(revision: &str) -> &str {
    ["refs/heads/", "refs/tags/"]
        .iter()
        .find_map(|prefix| revision.strip_prefix(prefix))
        .unwrap_or(revision)
}

/// A directory inside another one can change with it, so only separate paths differ.
fn different_path(wanted: &str, used: &str) -> Option<String> {
    let parts = |path: &str| -> Vec<String> {
        path.split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .map(str::to_string)
            .collect()
    };
    let (left, right) = (parts(wanted), parts(used));
    left.iter()
        .zip(&right)
        .any(|(left, right)| left != right)
        .then(|| format!("Reads path {used}, not {wanted}."))
}

/// Adds what an `ApplicationSet` relates by owner UID: the set that generated a consumer, and the
/// Applications of the set the user opened.
fn generated(
    index: &mut Index<'_>,
    source: &Node,
    own: bool,
    this: Option<usize>,
    placed: &mut Vec<Placed>,
) {
    let nodes = index.nodes;
    // The set itself can be missing from the list, when only reading it by name is permitted.
    let opened = own && source.object.kind == "ApplicationSet" && source.object.uid.is_some();
    let related = |node: &Node, link: &DeliveryEvidence| Placed {
        consumer: SourceConsumer {
            provider: node.provider,
            object: node.object.clone(),
            via: source.object.clone(),
            depth: 1,
            basis: DeliveryBasis::LiveObservation,
            links: vec![link.clone()],
            repository: None,
            differs: None,
            generated_by: node.owner.as_ref().map(|owner| owner.object.clone()),
            applied: node
                .locations
                .first()
                .and_then(|location| location.applied.clone()),
            revision_state: SourceRevisionState::Unknown,
            revision_note: Some("The ApplicationSet reports no revision to compare with.".into()),
        },
        parent: None,
        offers: None,
        passes: SourceRevisionState::Unknown,
        source_path: None,
    };
    for (position, node) in nodes.iter().enumerate() {
        let Some(owner) = &node.owner else { continue };
        if opened && owner.object.uid == source.object.uid {
            match index.placed.get(&position).copied() {
                Some(known) => {
                    let consumer = &mut placed[known].consumer;
                    consumer.basis = DeliveryBasis::LiveObservation;
                    consumer.links.insert(0, owner.link.clone());
                }
                None => {
                    place(index, position, related(node, &owner.link), placed);
                }
            }
            continue;
        }
        if Some(position) != this && !index.placed.contains_key(&position) {
            continue;
        }
        let set = index
            .names
            .get(&key(&owner.object))
            .copied()
            .filter(|set| nodes[*set].object.uid == owner.object.uid);
        if let Some(set) = set
            && !index.placed.contains_key(&set)
        {
            let mut parent = related(&nodes[set], &owner.link);
            parent.consumer.revision_note =
                Some("An ApplicationSet reports no revision. See its Applications.".into());
            place(index, set, parent, placed);
        }
    }
}

/// Each chain in order: a consumer, then those that take content from it.
fn in_order(placed: Vec<Placed>) -> Vec<SourceConsumer> {
    let mut children: HashMap<Option<usize>, Vec<usize>> = HashMap::new();
    for (index, consumer) in placed.iter().enumerate() {
        children.entry(consumer.parent).or_default().push(index);
    }
    let mut consumers: Vec<_> = placed
        .into_iter()
        .map(|placed| Some(placed.consumer))
        .collect();
    let mut ordered = Vec::new();
    let mut pending = children.remove(&None).unwrap_or_default();
    pending.reverse();
    while let Some(next) = pending.pop() {
        if ordered.len() == MAX_CONSUMERS {
            break;
        }
        ordered.extend(consumers[next].take());
        if let Some(mut next) = children.remove(&Some(next)) {
            next.reverse();
            pending.extend(next);
        }
    }
    ordered
}
