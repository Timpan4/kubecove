import type {
	CapacityChain,
	CapacityFindingKind,
	CapacityLimitRange,
	CapacityNodes,
	CapacityProvider,
	CapacityQuota,
	MeasuredUse,
	NodeObstacleKind,
} from "@/lib/access-capacity-types";
import type { DeliveryObjectRef } from "@/lib/delivery-types";
import type { ResourceSummary } from "@/lib/types";
import type { WorkloadDiagnosis } from "@/lib/workload-diagnosis-types";
import {
	amountText,
	autoscalerBlock,
	conditionRows,
	creationBlocks,
	diagnosisBlocks,
	type DiagnosisBlock,
	type DiagnosisRow,
	eventRows,
	GAP_LABELS,
	joined,
	type Time,
} from "./workload-diagnosis";

// The GPUI inspector builds the same blocks from the same chain.

const KINDS = ["Pod", "Deployment", "ReplicaSet", "StatefulSet", "DaemonSet", "Job"];
const NOT_KNOWN = "Not known";
const FINDINGS = {
	quotaExhausted: "Quota",
	missingMetric: "Missing metric",
	unsatisfiedConstraint: "Constraint",
	insufficientRoom: "Node room",
	atMaximum: "Maximum replicas",
} satisfies Record<CapacityFindingKind, string>;
const OBSTACLES = {
	cordoned: "cordoned",
	taint: "untolerated taint",
	nodeSelector: "node selector",
	nodeAffinity: "node affinity",
} satisfies Record<NodeObstacleKind, string>;
const PROVIDERS = { keda: "KEDA", karpenter: "Karpenter" } satisfies Record<CapacityProvider["provider"], string>;

/** Whether "Explain capacity" is offered. */
export function capacityApplies(resource: ResourceSummary): boolean {
	return !resource.dynamic && Boolean(resource.namespace) && KINDS.includes(resource.kind);
}

export interface CapacityView {
	/** What limits the workload now, first. */
	findings: DiagnosisBlock;
	/** The chain, then what is not known. Both stay visible. */
	lead: DiagnosisBlock[];
	/** Shown on demand. */
	evidence: DiagnosisBlock[];
	/** Points to the Diagnosis section for the blocks it already shows. */
	stated?: string;
}

/** `diagnosis` is what the Diagnosis section above shows. A block leaves only when every row of it is there. */
export function capacityView(chain: CapacityChain, diagnosis: WorkloadDiagnosis | undefined, time: Time): CapacityView {
	const [findings, path, ...rest] = capacityBlocks(chain, time);
	const shown = (diagnosis ? diagnosisBlocks(diagnosis, time) : []).map(({ rows }) => new Set(rows.map(rowText)));
	const isStated = ({ rows }: DiagnosisBlock) => shown.some((texts) => rows.every((item) => texts.has(rowText(item))));
	const gaps = rest.filter(({ title }) => title === NOT_KNOWN);
	const evidence = rest.filter(({ title }) => title !== NOT_KNOWN);
	const stated = evidence.filter(isStated).map(({ title }) => title);
	return {
		findings,
		lead: [path, ...gaps],
		evidence: evidence.filter((block) => !isStated(block)),
		...(stated.length > 0 && { stated: `${listed(stated)} ${stated.length > 1 ? "are" : "is"} in` }),
	};
}

const rowText = ({ label, value }: DiagnosisRow) => `${label}: ${value}`;

function listed(titles: string[]): string {
	return titles.length > 1 ? `${titles.slice(0, -1).join(", ")} and ${titles.at(-1)}` : titles.join("");
}

/** The findings and the chain are always the first two. */
export function capacityBlocks(chain: CapacityChain, time: Time): [DiagnosisBlock, DiagnosisBlock, ...DiagnosisBlock[]] {
	const blocks: [DiagnosisBlock, DiagnosisBlock, ...DiagnosisBlock[]] = [
		{
			title: "Findings",
			note: "From the objects as they are now. This does not predict where a Pod can go.",
			rows: chain.findings.length > 0
				? chain.findings.map(({ kind, summary, object }) => row(FINDINGS[kind], summary, object?.uid === chain.object.uid ? undefined : object))
				: [row("Now", chain.gaps.length > 0
					? "No cause found in what could be read. Some evidence is missing."
					: "Nothing that was read limits this workload.")],
		},
		chainBlock(chain),
	];
	if (chain.pending) {
		const { condition, reasons, events } = chain.pending;
		const rows = conditionRows(condition);
		for (const reason of reasons?.reasons ?? []) rows.push(row(`${reason.nodes} of ${reasons?.nodes} nodes`, reason.text));
		rows.push(...eventRows(events, condition?.message, time));
		blocks.push({ title: "Scheduler report", note: "Quoted from the scheduler.", rows: rows.length > 0 ? rows : [row("PodScheduled", "not reported")] });
	}
	if (chain.creation) blocks.push(...creationBlocks(chain.creation, chain.object, time).slice(0, 1));
	blocks.push(
		{
			title: "Requests of one Pod",
			note: "From the Pod spec, counted as the scheduler counts them. Not measured use.",
			rows: orNone(chain.requests.map(({ resource, amount, basis }) => row(resource, `${amount} · ${basis}`)), "Requests"),
		},
		measuredBlock(chain.measured, time),
	);
	blocks.push(...(chain.autoscalers ?? []).map(autoscalerBlock));
	if (chain.quotas) blocks.push(quotaBlock(chain.quotas));
	if (chain.limitRanges?.length) blocks.push(limitRangeBlock(chain.limitRanges));
	if (chain.constraints.length > 0) {
		blocks.push({
			title: "Declared constraints",
			note: "From the Pod spec. Only required rules, except where marked.",
			rows: chain.constraints.map(({ label, value, field }) => row(label, `${value} · ${field}`)),
		});
	}
	if (chain.nodes) blocks.push(nodesBlock(chain.nodes));
	blocks.push(...chain.providers.filter(({ state }) => state === "read").map(providerBlock));
	if (chain.gaps.length > 0) {
		blocks.push({ title: NOT_KNOWN, note: "This explanation is partial.", rows: chain.gaps.map((gap) => row(GAP_LABELS[gap.reason], gap.message)) });
	}
	return blocks;
}

function row(label: string, value: string, open?: DeliveryObjectRef): DiagnosisRow {
	return { label, value, ...(open && { open }) };
}

function orNone(rows: DiagnosisRow[], label: string): DiagnosisRow[] {
	return rows.length > 0 ? rows : [row(label, "None")];
}

function chainBlock({ object, owners, pods }: CapacityChain): DiagnosisBlock {
	const rows = [row(object.kind, object.name), ...owners.map((owner) => row(owner.kind, owner.name, owner))];
	if (pods) rows.push(row("Pods", joined(`${pods.running} running`, `${pods.waiting} waiting for a node`, pods.desired !== undefined && `${pods.desired} wanted`)));
	return { title: "From Pod to workload", note: "Matched by owner UID.", rows };
}

function measuredBlock(measured: MeasuredUse | undefined, time: Time): DiagnosisBlock {
	if (!measured) return { title: "Measured use", rows: [row("Use", "No sample of a running Pod")] };
	const sampled = measured.sampledAt ? ` The oldest is from ${time(measured.sampledAt)}.` : "";
	return {
		title: "Measured use",
		note: `Samples of ${measured.pods} running ${measured.pods === 1 ? "Pod" : "Pods"}, next to what the same Pods request.${sampled}`,
		rows: measured.amounts.map(({ resource, used, requested }) => row(resource, `${used} used · ${requested ?? "none"} requested`)),
	};
}

function quotaBlock(quotas: CapacityQuota[]): DiagnosisBlock {
	const rows = quotas.flatMap(({ object, scopes, limits }) => [
		row("Quota", joined(object.name, scopes.length > 0 && `only ${scopes.join(", ")}`), object),
		...limits.map(({ resource, used, hard, perPod, short }) =>
			row(resource, joined(`${used ?? "not reported"} used of ${hard}`, perPod && `one more Pod adds ${perPod}${short ? " (too much)" : ""}`))),
	]);
	return { title: "Quotas", note: "Used and hard from the quota status. Quotas count requests and limits, not measured use.", rows: orNone(rows, "Quota") };
}

function limitRangeBlock(ranges: CapacityLimitRange[]): DiagnosisBlock {
	return {
		title: "Limit ranges",
		note: "Applied when a Pod is created, not to Pods that exist.",
		rows: ranges.flatMap(({ object, limits }) => [
			row("LimitRange", object.name, object),
			...limits.map(({ appliesTo, resource, min, max, defaultRequest, defaultLimit }) => row(`${appliesTo} ${resource}`, joined(
				min && `min ${min}`,
				max && `max ${max}`,
				defaultRequest && `default request ${defaultRequest}`,
				defaultLimit && `default limit ${defaultLimit}`,
			))),
		]),
	};
}

function nodesBlock({ read, podsRead, nodes, notCompared }: CapacityNodes): DiagnosisBlock {
	const source = podsRead === undefined
		? `Allocatable from the status of ${read} nodes. The requests already on them were not read.`
		: `Allocatable from the status of ${read} nodes, less the requests of ${podsRead} Pods. Not measured use.`;
	return {
		title: "Nodes",
		note: nodes.length < read ? `${source} Showing ${nodes.length} nodes.` : source,
		rows: [
			...nodes.map(({ name, amounts, obstacles }) => row(name, joined(
				...obstacles.map(({ kind, detail }) => (detail ? `${OBSTACLES[kind]} ${detail}` : OBSTACLES[kind])),
				...amounts.map(amountText),
			))),
			...(notCompared.length > 0 ? [row("Not compared", notCompared.join(", "))] : []),
		],
	};
}

function providerBlock({ provider, objects }: CapacityProvider): DiagnosisBlock {
	return {
		title: PROVIDERS[provider],
		rows: orNone(objects.flatMap(({ object, relation, facts, conditions }) => [
			row(object.kind, `${object.name} · ${relation}`, object),
			...facts.map(({ label, value }) => row(label, value)),
			...conditions.map((item) => row(item.conditionType, joined(item.status, item.reason, item.message))),
		]), "Related objects"),
	};
}
