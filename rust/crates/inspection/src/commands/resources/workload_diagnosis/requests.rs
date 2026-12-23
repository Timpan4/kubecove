//! Pod requests, counted as the Kubernetes scheduler counts them.
use crate::commands::quantity::Quantity;
use crate::models::EffectiveRequest;
use serde::Deserialize;
use std::collections::BTreeMap;

pub(super) type Amounts = BTreeMap<String, Quantity>;
type Declared = BTreeMap<String, String>;

/// The parts of a Pod spec that requests are counted from, for whole-cluster Pod lists.
#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RequestSpec {
    pub(super) node_name: Option<String>,
    containers: Option<Vec<Container>>,
    init_containers: Option<Vec<Container>>,
    overhead: Option<Declared>,
    resources: Option<Resources>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Container {
    name: String,
    restart_policy: Option<String>,
    resources: Option<Resources>,
}

#[derive(Clone, Default, Deserialize)]
struct Resources {
    requests: Option<Declared>,
}

/// Requests in one Pod. `basis` names the spec parts behind each amount.
pub(super) struct PodRequests {
    pub(super) amounts: Amounts,
    basis: BTreeMap<String, String>,
}

/// `None` for an amount Kubernetes would not have accepted, so a sum never omits it silently.
fn parsed(declared: Option<&Declared>) -> Option<Amounts> {
    declared
        .into_iter()
        .flatten()
        .map(|(resource, amount)| Some((resource.clone(), Quantity::parse(amount)?)))
        .collect()
}

fn add(total: &mut Amounts, more: &Amounts) {
    for (resource, amount) in more {
        let sum = total.entry(resource.clone()).or_default();
        *sum = *sum + *amount;
    }
}

/// Mirrors `PodRequests` in `k8s.io/component-helpers/resource`: containers and sidecars run
/// together, each ordinary init container runs beside the sidecars started before it, and the
/// larger of the two counts. Pod-level requests replace that, and overhead comes on top.
pub(super) fn pod_requests(spec: &RequestSpec) -> Option<PodRequests> {
    let container_requests =
        |container: &Container| parsed(container.resources.as_ref()?.requests.as_ref());
    let requests = |container: &Container| match &container.resources {
        Some(_) => container_requests(container),
        None => Some(Amounts::new()),
    };

    let mut amounts = Amounts::new();
    for container in spec.containers.iter().flatten() {
        add(&mut amounts, &requests(container)?);
    }
    let regular: Vec<String> = amounts.keys().cloned().collect();
    let mut sidecars = Amounts::new();
    let mut init_steps: Vec<(&str, bool, Amounts)> = Vec::new();
    for container in spec.init_containers.iter().flatten() {
        let mut own = requests(container)?;
        if container.restart_policy.as_deref() == Some("Always") {
            add(&mut amounts, &own);
            add(&mut sidecars, &own);
        } else {
            add(&mut own, &sidecars);
            init_steps.push((&container.name, !sidecars.is_empty(), own));
        }
    }

    let mut basis: BTreeMap<String, String> = amounts
        .keys()
        .map(|resource| {
            let parts = match (regular.contains(resource), sidecars.contains_key(resource)) {
                (true, true) => "containers + sidecars",
                (true, false) => "containers",
                (false, _) => "sidecars",
            };
            (resource.clone(), parts.to_string())
        })
        .collect();
    for (name, beside_sidecars, step) in &init_steps {
        for (resource, amount) in step {
            let current = amounts.entry(resource.clone()).or_default();
            if *amount > *current {
                *current = *amount;
                let sidecars = if *beside_sidecars { " + sidecars" } else { "" };
                basis.insert(resource.clone(), format!("init container {name}{sidecars}"));
            }
        }
    }
    let pod_level = spec.resources.as_ref();
    for (resource, amount) in parsed(pod_level.and_then(|level| level.requests.as_ref()))? {
        basis.insert(resource.clone(), "Pod-level requests".into());
        amounts.insert(resource, amount);
    }
    let overhead = parsed(spec.overhead.as_ref())?;
    for resource in overhead.keys() {
        basis
            .entry(resource.clone())
            .and_modify(|basis| basis.push_str(" + overhead"))
            .or_insert_with(|| "overhead".into());
    }
    add(&mut amounts, &overhead);
    amounts.retain(|_, amount| !amount.is_zero());
    Some(PodRequests { amounts, basis })
}

impl PodRequests {
    pub(super) fn rows(&self) -> Vec<EffectiveRequest> {
        self.amounts
            .iter()
            .map(|(resource, amount)| EffectiveRequest {
                resource: resource.clone(),
                amount: display(resource, *amount),
                basis: self.basis.get(resource).cloned().unwrap_or_default(),
            })
            .collect()
    }
}

/// Text in the resource's usual unit. A leading `~` marks an amount rounded toward zero.
pub(super) fn display(resource: &str, amount: Quantity) -> String {
    const UNIT: i128 = 1_000_000_000;
    let sign = if amount.nanos() < 0 { "-" } else { "" };
    let nanos = amount.nanos().abs();
    if resource == "cpu" {
        const MILLI: i128 = UNIT / 1000;
        let about = if nanos % MILLI == 0 { "" } else { "~" };
        return match nanos % UNIT {
            0 => format!("{sign}{}", nanos / UNIT),
            _ => format!("{about}{sign}{}m", nanos / MILLI),
        };
    }
    let whole = nanos / UNIT;
    let mut about = nanos % UNIT != 0;
    let binary =
        matches!(resource, "memory" | "ephemeral-storage") || resource.starts_with("hugepages-");
    let unit = [("Ti", 40), ("Gi", 30), ("Mi", 20), ("Ki", 10)]
        .into_iter()
        .find(|(_, shift)| binary && whole >= 1 << shift);
    let text = match unit {
        Some((suffix, shift)) => {
            let hundredths = (whole * 100) >> shift;
            about |= hundredths << shift != whole * 100;
            match (hundredths / 100, hundredths % 100) {
                (whole, 0) => format!("{whole}{suffix}"),
                (whole, part) if part % 10 == 0 => format!("{whole}.{}{suffix}", part / 10),
                (whole, part) => format!("{whole}.{part:02}{suffix}"),
            }
        }
        None => whole.to_string(),
    };
    format!("{}{sign}{text}", if about { "~" } else { "" })
}
