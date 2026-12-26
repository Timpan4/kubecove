//! The capacity chain as titled rows. `capacity-chain.ts` builds the same blocks.
use super::{
    Block, NOT_REPORTED, Row, Time, amount_text, autoscaler_block, block, condition_block_rows,
    creation_blocks, event_rows, gap_label, joined, opens, row,
};
use kubecove_lib::models::{
    CapacityChain, CapacityFindingKind, CapacityLimitRange, CapacityNode, CapacityNodes,
    CapacityProvider, CapacityProviderKind, CapacityProviderState, CapacityQuota, MeasuredUse,
    NodeObstacle, NodeObstacleKind, PendingPod, WorkloadDiagnosis,
};

/// `CapacityView` in `capacity-chain.ts`.
pub(in super::super) struct View {
    /// What limits the workload now.
    pub findings: Block,
    /// The chain, and what could not be read.
    pub lead: Vec<Block>,
    /// Where the findings come from, shown on request.
    pub evidence: Vec<Block>,
    /// Names the blocks that the Diagnosis section already shows, up to the link to it.
    pub stated: Option<String>,
}

/// Leaves a block to the Diagnosis section only when one block there has all of its rows. The two
/// reads happen at different times, so a block that differs stays.
pub(in super::super) fn view(
    chain: &CapacityChain,
    diagnosis: Option<&WorkloadDiagnosis>,
    time: Time,
) -> View {
    let shown = diagnosis.map_or_default(|diagnosis| super::blocks(diagnosis, time));
    let is_stated = |block: &Block| {
        shown.iter().any(|shown| {
            block.rows.iter().all(|row| {
                let same = |other: &Row| other.label == row.label && other.value == row.value;
                shown.rows.iter().any(same)
            })
        })
    };
    let (stated, evidence): (Vec<_>, Vec<_>) = evidence_blocks(chain, time)
        .into_iter()
        .partition(is_stated);
    let mut lead = vec![chain_block(chain)];
    lead.extend(gaps_block(chain));
    View {
        findings: findings_block(chain),
        lead,
        evidence,
        stated: stated_text(&stated),
    }
}

fn stated_text(blocks: &[Block]) -> Option<String> {
    let titles: Vec<_> = blocks.iter().map(|block| block.title.as_str()).collect();
    match titles.as_slice() {
        [] => None,
        [title] => Some(format!("{title} is in")),
        [titles @ .., last] => Some(format!("{} and {last} are in", titles.join(", "))),
    }
}

fn evidence_blocks(chain: &CapacityChain, time: Time) -> Vec<Block> {
    let mut blocks = Vec::new();
    blocks.extend(
        chain
            .pending
            .as_ref()
            .map(|pending| pending_block(pending, time)),
    );
    if let Some(creation) = &chain.creation {
        let mut refused = Vec::new();
        creation_blocks(&mut refused, creation, &chain.object, time);
        // The quotas have their own block below.
        blocks.extend(refused.into_iter().next());
    }
    let requests = chain.requests.iter();
    blocks.push(block(
        "Requests of one Pod",
        "From the Pod spec, counted as the scheduler counts them. Not measured use.",
        or_none(
            requests
                .map(|item| row(&item.resource, format!("{} · {}", item.amount, item.basis)))
                .collect(),
            "Requests",
        ),
    ));
    blocks.push(measured_block(chain.measured.as_ref(), time));
    blocks.extend(chain.autoscalers.iter().flatten().map(autoscaler_block));
    blocks.extend(chain.quotas.as_deref().map(quota_block));
    let ranges = chain.limit_ranges.as_deref();
    blocks.extend(
        ranges
            .filter(|ranges| !ranges.is_empty())
            .map(limit_range_block),
    );
    if !chain.constraints.is_empty() {
        let constraints = chain.constraints.iter();
        blocks.push(block(
            "Declared constraints",
            "From the Pod spec. Only required rules, except where marked.",
            constraints
                .map(|item| row(&item.label, format!("{} · {}", item.value, item.field)))
                .collect(),
        ));
    }
    blocks.extend(chain.nodes.as_ref().map(nodes_block));
    let read = |provider: &&CapacityProvider| provider.state == CapacityProviderState::Read;
    blocks.extend(chain.providers.iter().filter(read).map(provider_block));
    blocks
}

fn gaps_block(chain: &CapacityChain) -> Option<Block> {
    let gaps = chain.gaps.iter();
    (!chain.gaps.is_empty()).then(|| {
        block(
            "Not known",
            "This explanation is partial.",
            gaps.map(|gap| row(gap_label(gap.reason), &gap.message))
                .collect(),
        )
    })
}

fn or_none(mut rows: Vec<Row>, label: &str) -> Vec<Row> {
    if rows.is_empty() {
        rows.push(row(label, "None"));
    }
    rows
}

fn finding_label(kind: CapacityFindingKind) -> &'static str {
    match kind {
        CapacityFindingKind::QuotaExhausted => "Quota",
        CapacityFindingKind::MissingMetric => "Missing metric",
        CapacityFindingKind::UnsatisfiedConstraint => "Constraint",
        CapacityFindingKind::InsufficientRoom => "Node room",
        CapacityFindingKind::AtMaximum => "Maximum replicas",
    }
}

fn findings_block(chain: &CapacityChain) -> Block {
    let findings = chain.findings.iter().map(|finding| Row {
        // The open object itself needs no button.
        open: finding
            .object
            .clone()
            .filter(|object| object.uid != chain.object.uid),
        ..row(finding_label(finding.kind), &finding.summary)
    });
    let mut rows: Vec<Row> = findings.collect();
    if rows.is_empty() {
        let nothing = match chain.gaps.is_empty() {
            true => "Nothing that was read limits this workload.",
            false => "No cause found in what could be read. Some evidence is missing.",
        };
        rows.push(row("Now", nothing));
    }
    block(
        "Findings",
        "From the objects as they are now. This does not predict where a Pod can go.",
        rows,
    )
}

fn chain_block(chain: &CapacityChain) -> Block {
    let mut rows = vec![row(&chain.object.kind, &chain.object.name)];
    rows.extend(chain.owners.iter().map(|owner| opens(&owner.kind, owner)));
    if let Some(pods) = &chain.pods {
        let desired = pods.desired.map(|count| format!("{count} wanted"));
        let running = format!("{} running", pods.running);
        let waiting = format!("{} waiting for a node", pods.waiting);
        rows.push(row(
            "Pods",
            joined(&[Some(&running), Some(&waiting), desired.as_deref()]),
        ));
    }
    block("From Pod to workload", "Matched by owner UID.", rows)
}

fn pending_block(pending: &PendingPod, time: Time) -> Block {
    let condition = pending.condition.as_ref();
    let mut rows = condition_block_rows(condition);
    if let Some(reasons) = &pending.reasons {
        rows.extend(reasons.reasons.iter().map(|reason| {
            let label = format!("{} of {} nodes", reason.nodes, reasons.nodes);
            row(label, &reason.text)
        }));
    }
    rows.extend(event_rows(&pending.events, condition, time));
    if rows.is_empty() {
        rows.push(row("PodScheduled", NOT_REPORTED));
    }
    block("Scheduler report", "Quoted from the scheduler.", rows)
}

fn measured_block(measured: Option<&MeasuredUse>, time: Time) -> Block {
    let Some(measured) = measured else {
        return Block {
            title: "Measured use".into(),
            note: None,
            rows: vec![row("Use", "No sample of a running Pod")],
        };
    };
    let pods = match measured.pods {
        1 => "Pod",
        _ => "Pods",
    };
    let mut note = format!(
        "Samples of {} running {pods}, next to what the same Pods request.",
        measured.pods
    );
    if let Some(at) = &measured.sampled_at {
        note.push_str(&format!(" The oldest is from {}.", time(at)));
    }
    let amounts = measured.amounts.iter().map(|amount| {
        let requested = amount.requested.as_deref().unwrap_or("none");
        row(
            &amount.resource,
            format!("{} used · {requested} requested", amount.used),
        )
    });
    block("Measured use", note, amounts.collect())
}

fn quota_block(quotas: &[CapacityQuota]) -> Block {
    let mut rows = Vec::new();
    for quota in quotas {
        let scopes = match quota.scopes.is_empty() {
            true => None,
            false => Some(format!("only {}", quota.scopes.join(", "))),
        };
        rows.push(Row {
            value: joined(&[Some(&quota.object.name), scopes.as_deref()]),
            ..opens("Quota", &quota.object)
        });
        rows.extend(quota.limits.iter().map(|limit| {
            let used = limit.used.as_deref().unwrap_or(NOT_REPORTED);
            let used = format!("{used} used of {}", limit.hard);
            let more = limit.per_pod.as_ref().map(|amount| {
                let short = if limit.short { " (too much)" } else { "" };
                format!("one more Pod adds {amount}{short}")
            });
            row(&limit.resource, joined(&[Some(&used), more.as_deref()]))
        }));
    }
    block(
        "Quotas",
        "Used and hard from the quota status. Quotas count requests and limits, not measured use.",
        or_none(rows, "Quota"),
    )
}

fn limit_range_block(ranges: &[CapacityLimitRange]) -> Block {
    let mut rows = Vec::new();
    for range in ranges {
        rows.push(opens("LimitRange", &range.object));
        rows.extend(range.limits.iter().map(|limit| {
            let amounts = [
                ("min", &limit.min),
                ("max", &limit.max),
                ("default request", &limit.default_request),
                ("default limit", &limit.default_limit),
            ];
            let amounts = amounts
                .into_iter()
                .filter_map(|(label, amount)| Some(format!("{label} {}", amount.as_ref()?)));
            row(
                format!("{} {}", limit.applies_to, limit.resource),
                amounts.collect::<Vec<_>>().join(" · "),
            )
        }));
    }
    block(
        "Limit ranges",
        "Applied when a Pod is created, not to Pods that exist.",
        rows,
    )
}

fn obstacle_text(obstacle: &NodeObstacle) -> String {
    let label = match obstacle.kind {
        NodeObstacleKind::Cordoned => "cordoned",
        NodeObstacleKind::Taint => "untolerated taint",
        NodeObstacleKind::NodeSelector => "node selector",
        NodeObstacleKind::NodeAffinity => "node affinity",
    };
    match obstacle.detail.as_str() {
        "" => label.to_owned(),
        detail => format!("{label} {detail}"),
    }
}

fn nodes_block(nodes: &CapacityNodes) -> Block {
    let read = nodes.read;
    let mut note = match nodes.pods_read {
        None => format!(
            "Allocatable from the status of {read} nodes. The requests already on them were not read."
        ),
        Some(pods) => format!(
            "Allocatable from the status of {read} nodes, less the requests of {pods} Pods. Not measured use."
        ),
    };
    if nodes.nodes.len() < read {
        note.push_str(&format!(" Showing {} nodes.", nodes.nodes.len()));
    }
    let node_row = |node: &CapacityNode| {
        let obstacles = node.obstacles.iter().map(obstacle_text);
        let parts = obstacles.chain(node.amounts.iter().map(amount_text));
        row(&node.name, parts.collect::<Vec<_>>().join(" · "))
    };
    let mut rows: Vec<Row> = nodes.nodes.iter().map(node_row).collect();
    if !nodes.not_compared.is_empty() {
        rows.push(row("Not compared", nodes.not_compared.join(", ")));
    }
    block("Nodes", note, rows)
}

fn provider_block(provider: &CapacityProvider) -> Block {
    let title = match provider.provider {
        CapacityProviderKind::Keda => "KEDA",
        CapacityProviderKind::Karpenter => "Karpenter",
    };
    let mut rows = Vec::new();
    for item in &provider.objects {
        rows.push(Row {
            value: format!("{} · {}", item.object.name, item.relation),
            ..opens(&item.object.kind, &item.object)
        });
        rows.extend(item.facts.iter().map(|fact| row(&fact.label, &fact.value)));
        rows.extend(item.conditions.iter().map(|condition| {
            let text = [
                Some(condition.status.as_str()),
                condition.reason.as_deref(),
                condition.message.as_deref(),
            ];
            row(&condition.condition_type, joined(&text))
        }));
    }
    Block {
        title: title.into(),
        note: None,
        rows: or_none(rows, "Related objects"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// An amount that was not read must not look like zero, and must not look like enough.
    #[test]
    fn amounts_that_were_not_read_are_named_as_missing() {
        let object =
            |kind: &str| json!({"cluster": "c", "kind": kind, "namespace": "n", "name": "web"});
        let chain: CapacityChain = serde_json::from_value(json!({
            "cluster": "c", "readAt": "", "object": object("Deployment"), "owners": [], "findings": [],
            "requests": [], "constraints": [], "providers": [
                {"provider": "keda", "state": "unreadable", "objects": []},
                {"provider": "karpenter", "state": "read", "objects": []},
            ],
            "quotas": [{
                "object": object("ResourceQuota"), "scopes": ["BestEffort"],
                "limits": [{"resource": "pods", "hard": "5", "perPod": "1", "short": false}],
            }],
            "nodes": {
                "read": 2, "notCompared": ["topology spread"],
                "nodes": [{"name": "a", "obstacles": [], "amounts": [
                    {"resource": "cpu", "allocatable": "4", "short": false},
                ]}],
            },
            "gaps": [{"reason": "denied", "message": "Pods: you have no permission."}],
        }))
        .unwrap();
        let view = view(&chain, None, &|at| at.to_owned());
        let shown = |title: &str| {
            let blocks = std::iter::once(&view.findings).chain(&view.lead);
            let mut blocks = blocks.chain(&view.evidence);
            let block = blocks.find(|block| block.title == title)?;
            let rows = block.rows.iter();
            Some((
                block.note.clone().unwrap_or_default(),
                rows.map(|row| format!("{}: {}", row.label, row.value))
                    .collect::<Vec<_>>(),
            ))
        };
        let rows = |title: &str| shown(title).unwrap().1;
        assert_eq!(
            rows("Findings"),
            ["Now: No cause found in what could be read. Some evidence is missing."]
        );
        assert_eq!(rows("Measured use"), ["Use: No sample of a running Pod"]);
        assert_eq!(
            rows("Quotas"),
            [
                "Quota: web · only BestEffort",
                "pods: not reported used of 5 · one more Pod adds 1"
            ]
        );
        let (note, nodes) = shown("Nodes").unwrap();
        assert_eq!(
            note,
            "Allocatable from the status of 2 nodes. The requests already on them were not read. Showing 1 nodes."
        );
        assert_eq!(
            nodes,
            ["a: cpu 4 allocatable", "Not compared: topology spread"]
        );
        assert!(shown("KEDA").is_none());
        assert_eq!(rows("Karpenter"), ["Related objects: None"]);
    }

    fn waiting_chain() -> CapacityChain {
        let pod = json!({
            "cluster": "c", "kind": "Pod", "namespace": "n", "name": "web-0", "uid": "pod-uid",
        });
        serde_json::from_value(json!({
            "cluster": "c", "readAt": "", "object": pod, "owners": [], "providers": [], "gaps": [],
            "findings": [
                {"kind": "insufficientRoom", "summary": "No room.", "object": pod},
                {"kind": "quotaExhausted", "summary": "No quota.", "object": {
                    "cluster": "c", "kind": "ResourceQuota", "namespace": "n", "name": "compute", "uid": "quota-uid",
                }},
            ],
            "requests": [{"resource": "cpu", "amount": "3", "basis": "containers"}],
            "constraints": [{"label": "Node selector", "value": "pool=batch", "field": "spec.nodeSelector"}],
        }))
        .unwrap()
    }

    /// Diagnosis and Capacity are read at different times, so their rows can differ.
    #[test]
    fn only_blocks_that_diagnosis_shows_in_full_are_left_to_it() {
        let chain = waiting_chain();
        let time: Time = &|at| at.to_owned();
        let shown = |selector: &str| {
            let diagnosis: WorkloadDiagnosis = serde_json::from_value(json!({
                "cluster": "c", "readAt": "", "object": chain.object, "owners": [], "gaps": [],
                "scheduling": {
                    "events": [], "claims": [], "requests": chain.requests,
                    "constraints": [{"label": "Node selector", "value": selector, "field": "spec.nodeSelector"}],
                },
            }))
            .unwrap();
            let view = view(&chain, Some(&diagnosis), time);
            let evidence = view.evidence.into_iter().map(|block| block.title);
            (
                view.stated.unwrap_or_default(),
                evidence.collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            shown("pool=batch"),
            (
                "Requests of one Pod and Declared constraints are in".into(),
                vec!["Measured use".to_owned()]
            )
        );
        assert_eq!(
            shown("pool=other"),
            (
                "Requests of one Pod is in".into(),
                vec!["Measured use".to_owned(), "Declared constraints".to_owned()]
            )
        );
        let alone = view(&chain, None, time);
        assert_eq!((alone.stated, alone.evidence.len()), (None, 3));
    }

    #[test]
    fn a_finding_about_the_open_object_does_not_open_it_again() {
        let view = view(&waiting_chain(), None, &|at| at.to_owned());
        let opens: Vec<_> = view.findings.rows.iter().map(|row| &row.open).collect();
        assert!(opens[0].is_none());
        assert_eq!(opens[1].as_ref().unwrap().name, "compute");
    }
}
