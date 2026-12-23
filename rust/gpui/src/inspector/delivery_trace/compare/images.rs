//! What two copies run, by container, from the Pods each trace read.
use super::{Named, SideRead, Statement, is_identified, short_hashes};
use kubecove_lib::models::{DeliveryPodRevision, DeliveryTrace};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Container {
    /// Images in ready containers, with the image IDs reported for each. `None` is unreported.
    ready: BTreeMap<String, BTreeSet<Option<String>>>,
    /// Images whose container is not ready. A Pod of the current revision speaks before an old one.
    waiting: BTreeMap<String, Waiting>,
}

struct Waiting {
    reason: Option<String>,
    old: bool,
}

#[derive(Default)]
struct Observed {
    containers: BTreeMap<String, Container>,
    /// Every Pod was read, so an image that is absent does not run.
    complete: bool,
    pods: usize,
}

fn observe(read: SideRead) -> Observed {
    let SideRead::Read(trace) = read else {
        return Observed::default();
    };
    let [workload] = trace.workloads.as_slice() else {
        return Observed::default();
    };
    if !is_identified(trace) {
        return Observed::default();
    }
    // A Pod's trace reads its whole workload, but only that Pod is compared.
    let single = trace.target.kind == "Pod";
    let mut observed = Observed::default();
    for pod in &workload.pods {
        if single && pod.object.name != trace.target.name {
            continue;
        }
        observed.pods += 1;
        let old = pod.revision == Some(DeliveryPodRevision::Previous);
        for item in &pod.containers {
            let container = observed.containers.entry(item.name.clone()).or_default();
            if item.ready {
                let ids = container.ready.entry(item.image.clone()).or_default();
                ids.insert(item.image_id.clone());
            } else if !old || !container.waiting.contains_key(&item.image) {
                let reason = item.reason.clone();
                let waiting = Waiting { reason, old };
                container.waiting.insert(item.image.clone(), waiting);
            }
        }
    }
    observed.complete = if single {
        observed.pods == 1
    } else {
        !workload.pods_truncated
    };
    observed
}

fn runs(name: &str, observed: &Observed, container: &Container) -> String {
    let ready = join(container.ready.keys().cloned());
    let waiting = join(
        container
            .waiting
            .iter()
            .map(|(image, Waiting { reason, old })| {
                match (reason, old.then_some("old revision")) {
                    (Some(reason), Some(old)) => format!("{image} not ready ({reason}, {old})"),
                    (Some(why), None) => format!("{image} not ready ({why})"),
                    (None, Some(old)) => format!("{image} not ready ({old})"),
                    (None, None) => format!("{image} not ready"),
                }
            }),
    );
    let partly = if observed.complete {
        ""
    } else {
        " in the Pods that were read"
    };
    match (ready.is_empty(), waiting.is_empty()) {
        (false, true) => format!("{name} runs {ready}{partly}"),
        (false, false) => format!("{name} runs {ready}, with {waiting}{partly}"),
        (true, false) => format!("{name} has {waiting}{partly}"),
        (true, true) if !observed.complete => format!("{name} is unverified"),
        (true, true) if observed.pods == 0 => format!("{name} has no Pods"),
        (true, true) => format!("{name} has no such container"),
    }
}

fn join(parts: impl Iterator<Item = String>) -> String {
    parts.collect::<Vec<_>>().join(" and ")
}

/// In the order that decides the headline: the first one any container has.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Verdict {
    Different,
    Digests,
    Unverified,
    Names,
    Same,
}

/// What an image ID names: a digest in a registry, or an image a runtime stored.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Identity {
    registry: bool,
    digest: String,
}

/// `None` for any other form.
fn identity(image_id: &str) -> Option<Identity> {
    // The Docker runtime writes its name before both forms.
    let id = ["docker-pullable://", "docker://"]
        .iter()
        .find_map(|prefix| image_id.strip_prefix(prefix))
        .unwrap_or(image_id);
    let is_hex = |text: &str| {
        text.bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    };
    let (registry, digest) = id
        .rsplit_once('@')
        .map_or((false, id), |(_, digest)| (true, digest));
    let hex = digest
        .strip_prefix("sha256:")
        .or_else(|| digest.strip_prefix("sha512:"));
    let digest = if hex.is_some_and(|hex| !hex.is_empty() && is_hex(hex)) {
        digest.to_owned()
    } else if !registry && digest.len() == 64 && is_hex(digest) {
        format!("sha256:{digest}")
    } else {
        return None;
    };
    Some(Identity { registry, digest })
}

fn digest_verdict(left: &Container, right: &Container) -> Verdict {
    let mut verdict = Verdict::Same;
    for (image, left_ids) in &left.ready {
        let Some(right_ids) = right.ready.get(image) else {
            continue;
        };
        let identities = |ids: &BTreeSet<Option<String>>| -> Option<BTreeSet<Identity>> {
            ids.iter().map(|id| identity(id.as_ref()?)).collect()
        };
        let comparable =
            identities(left_ids)
                .zip(identities(right_ids))
                .filter(|(ours, theirs)| {
                    // A registry digest and a bare image ID name different things, so they are not
                    // compared.
                    let mut kinds = ours.iter().chain(theirs).map(|id| id.registry);
                    let first = kinds.next();
                    kinds.all(|kind| Some(kind) == first)
                });
        match comparable {
            None => verdict = verdict.min(Verdict::Names),
            Some((ours, theirs)) if ours != theirs => verdict = verdict.min(Verdict::Digests),
            Some(_) => {}
        }
    }
    verdict
}

fn verdict(left: &Observed, right: &Observed, a: &Container, b: &Container) -> Verdict {
    let missing = |from: &Container, other: &Observed, there: &Container| {
        other.complete
            && from
                .ready
                .keys()
                .any(|image| !there.ready.contains_key(image))
    };
    if missing(a, right, b) || missing(b, left, a) {
        Verdict::Different
    } else if !left.complete || !right.complete || a.ready.is_empty() {
        Verdict::Unverified
    } else {
        digest_verdict(a, b)
    }
}

fn digests(container: &Container) -> String {
    let ids: BTreeSet<_> = container
        .ready
        .values()
        .flatten()
        .map(|id| match id {
            Some(id) => short_hashes(&identity(id).map_or_else(|| id.clone(), |id| id.digest)),
            None => "not reported".to_owned(),
        })
        .collect();
    join(ids.into_iter())
}

pub(super) fn compare(left: Named, right: Named) -> Statement {
    let both = format!("{} and {}", left.name, right.name);
    if matches!(left.read, SideRead::Loading) || matches!(right.read, SideRead::Loading) {
        return Statement::new(format!("Reading what {both} run."));
    }
    let (a, b) = (observe(left.read), observe(right.read));
    let absent = Container::default();
    let mut worst = None;
    let mut lines = Vec::new();
    let names: BTreeSet<_> = a.containers.keys().chain(b.containers.keys()).collect();
    for name in names {
        let in_left = a.containers.get(name).unwrap_or(&absent);
        let in_right = b.containers.get(name).unwrap_or(&absent);
        let found = verdict(&a, &b, in_left, in_right);
        worst = Some(worst.map_or(found, |worst: Verdict| worst.min(found)));
        let mut line = format!(
            "{name}: {}; {}.",
            runs(left.name, &a, in_left),
            runs(right.name, &b, in_right)
        );
        if found == Verdict::Digests {
            line.push_str(&format!(
                " Digests: {} and {}.",
                digests(in_left),
                digests(in_right)
            ));
        }
        lines.push(line);
    }
    if lines.is_empty() {
        lines.push(format!(
            "{}; {}.",
            runs(left.name, &a, &absent),
            runs(right.name, &b, &absent)
        ));
    }
    let headline = match worst.unwrap_or(Verdict::Unverified) {
        Verdict::Different => format!("{both} run different images."),
        Verdict::Digests => format!("{both} run the same image names with different digests."),
        Verdict::Unverified => format!("It is not verified whether {both} run the same images."),
        Verdict::Names => {
            format!("{both} run the same image names. Their digests could not be compared.")
        }
        Verdict::Same => format!("{both} run the same images."),
    };
    Statement { headline, lines }
}

/// Whether any Pod is ready, which is live evidence and never a delivery.
pub(super) fn runs_ready(trace: &DeliveryTrace) -> bool {
    is_identified(trace)
        && trace
            .workloads
            .iter()
            .any(|workload| workload.pods.iter().any(|pod| pod.ready))
}
