import type { DeliveryGapReason, DeliveryObjectRef } from "@/lib/delivery-types";
import type { LogTarget } from "@/lib/path-state";
import type { JsonObject, ResourceSummary } from "@/lib/types";
import type {
	AutoscalerStatus,
	CreationRefusal,
	CronJobRuns,
	FailedContainer,
	JobOutcome,
	JobState,
	NodeAmount,
	NodeCapacity,
	PodScheduling,
	ReportedCondition,
	ReportedEvent,
	WorkloadDiagnosis,
} from "@/lib/workload-diagnosis-types";

// `rust/gpui/src/inspector/details_tab/diagnosis/blocks.rs` builds the same blocks.

export interface DiagnosisRow {
	label: string;
	value: string;
	/** The object the row names, which the user can open. */
	open?: DeliveryObjectRef;
	/** The container run whose logs `open` shows. */
	logs?: LogTarget;
}

export interface DiagnosisBlock {
	title: string;
	/** Where the numbers come from and what they do not say. */
	note?: string;
	rows: DiagnosisRow[];
}

export type Time = (timestamp: string) => string;

const NOT_REPORTED = "not reported";
const STATES = { failed: "Failed", complete: "Complete", suspended: "Suspended", running: "Not finished" } satisfies Record<JobState, string>;
export const GAP_LABELS = {
	denied: "Denied",
	missing: "Missing",
	unavailable: "Unavailable",
	truncated: "Truncated",
	notReported: "Not reported",
} satisfies Record<DeliveryGapReason, string>;

interface StatusFields {
	phase?: string;
	replicas?: number;
	desiredNumberScheduled?: number;
	currentNumberScheduled?: number;
	failed?: number;
	active?: number;
	conditions?: { type?: string; status?: string }[];
}

/** Whether the object shows a state the diagnosis explains, so a healthy object starts no read. */
export function diagnosisApplies(resource: ResourceSummary, status: JsonObject | undefined, deleting: boolean): boolean {
	if (resource.dynamic || !resource.namespace || !status) return false;
	// SAFETY: `status` is the Kubernetes status of the built-in kinds below, whose fields have these types.
	const fields = status as StatusFields;
	const conditions = Array.isArray(fields.conditions) ? fields.conditions : [];
	const isTrue = (...types: string[]) => conditions.some((item) => item.status === "True" && types.includes(item.type ?? ""));
	const desired = Number(resource.ready?.split("/")[1] ?? 0);
	switch (resource.kind) {
		case "Pod":
			return fields.phase === "Pending" && !deleting && !isTrue("PodScheduled");
		case "Deployment":
		case "ReplicaSet":
		case "StatefulSet":
			return isTrue("ReplicaFailure") || (fields.replicas ?? 0) < desired;
		case "DaemonSet":
			return (fields.currentNumberScheduled ?? 0) < (fields.desiredNumberScheduled ?? 0);
		case "Job":
			return (fields.failed ?? 0) > 0 || isTrue("Failed", "FailureTarget") || (!fields.active && !isTrue("Complete", "Suspended"));
		case "CronJob":
			return true;
		default:
			return false;
	}
}

export function diagnosisBlocks(diagnosis: WorkloadDiagnosis, time: Time): DiagnosisBlock[] {
	const { scheduling, creation, autoscalers, job, cronJob, owners, gaps } = diagnosis;
	const blocks = [
		...(scheduling ? schedulingBlocks(scheduling, time) : []),
		...(creation ? creationBlocks(creation, diagnosis.object, time) : []),
		...(job ? jobBlocks(job, time) : []),
		...(cronJob ? [cronBlock(cronJob, time)] : []),
		...(autoscalers ?? []).map(autoscalerBlock),
	];
	if (blocks.length > 0 && owners.length > 0) {
		blocks.push({
			title: "Controlled by",
			note: "Matched by owner UID.",
			rows: owners.map((owner) => ({ label: owner.kind, value: owner.name, open: owner })),
		});
	}
	if (gaps.length > 0) {
		blocks.push({
			title: "Not known",
			note: "This explanation is partial.",
			rows: gaps.map((gap) => ({ label: GAP_LABELS[gap.reason], value: gap.message })),
		});
	}
	return blocks;
}

export const joined = (...parts: (string | undefined | false)[]) => parts.filter(Boolean).join(" · ");

export function conditionRows(condition: ReportedCondition | undefined): DiagnosisRow[] {
	if (!condition) return [];
	const rows = [{ label: condition.conditionType, value: joined(condition.status, condition.reason) }];
	if (condition.message) rows.push({ label: "Message", value: condition.message });
	return rows;
}

/** The Event text is left out when the condition already shows the same words. */
export function eventRows(events: ReportedEvent[], shown: string | undefined, time: Time): DiagnosisRow[] {
	return events.map((event) => {
		const seen = joined(
			event.count > 1 ? `Seen ${event.count} times` : "Seen once",
			event.lastSeenAt && `last ${time(event.lastSeenAt)}`,
		);
		return { label: `${event.reason} Event`, value: event.message === shown ? `Same message · ${seen}` : `${event.message} · ${seen}` };
	});
}

function schedulingBlocks(scheduling: PodScheduling, time: Time): DiagnosisBlock[] {
	const { node, condition, reasons, events, requests, constraints, claims, capacity } = scheduling;
	const report = conditionRows(condition);
	if (node) report.push({ label: "Assigned node", value: node });
	for (const reason of reasons?.reasons ?? []) {
		report.push({ label: `${reason.nodes} of ${reasons?.nodes} nodes`, value: reason.text });
	}
	report.push(...eventRows(events, condition?.message, time));
	if (report.length === 0) report.push({ label: "PodScheduled", value: NOT_REPORTED });
	const blocks: DiagnosisBlock[] = [
		{
			title: "Scheduler report",
			note: node
				? "The Pod has a node, so scheduling is done. Check its containers and Events."
				: reasons && `Reasons are split from the ${reasons.source}. One node can count toward several.`,
			rows: report,
		},
		{
			title: "Effective requests",
			note: "From the Pod spec, counted as the scheduler counts them. Not measured use.",
			rows: requests.length > 0
				? requests.map(({ resource, amount, basis }) => ({ label: resource, value: `${amount} · ${basis}` }))
				: [{ label: "Requests", value: "None read from the Pod spec" }],
		},
	];
	if (node) return blocks;
	if (capacity) blocks.push(capacityBlock(capacity));
	blocks.push({
		title: "Declared constraints",
		note: "From the Pod spec. Only required rules, except where marked.",
		rows: constraints.length > 0
			? constraints.map(({ label, value, field }) => ({ label, value: `${value} · ${field}` }))
			: [{ label: "Constraints", value: "None declared" }],
	});
	if (claims.length > 0) {
		blocks.push({
			title: "Volume claims",
			note: "Phase from the status of each claim.",
			rows: claims.map(({ object, phase }) => ({ label: phase ?? "Not read", value: object.name, open: object })),
		});
	}
	return blocks;
}

function capacityBlock({ nodesRead, podsRead, findings, nodes }: NodeCapacity): DiagnosisBlock {
	const source = podsRead === undefined
		? `Allocatable from the status of ${nodesRead} nodes. The requests already on them were not read.`
		: `Allocatable from the status of ${nodesRead} nodes, less the requests of ${podsRead} Pods. Not measured use.`;
	return {
		title: "Node capacity",
		note: nodes.length < nodesRead ? `${source} Showing ${nodes.length} nodes.` : source,
		rows: [
			...findings.map((finding) => ({ label: "Now", value: finding })),
			...nodes.map((node) => ({
				label: node.cordoned ? `${node.name} (cordoned)` : node.name,
				value: node.amounts.map(amountText).join(" · "),
			})),
		],
	};
}

export function amountText({ resource, allocatable, unrequested, short }: NodeAmount): string {
	const amount = unrequested === undefined
		? `${resource} ${allocatable} allocatable`
		: `${resource} ${unrequested} unrequested of ${allocatable}`;
	return short ? `${amount} (too little)` : amount;
}

export function creationBlocks(creation: CreationRefusal, object: DeliveryObjectRef, time: Time): DiagnosisBlock[] {
	const { controller, desired, observed, condition, events, quotas } = creation;
	const rows: DiagnosisRow[] = [];
	if (controller.uid !== object.uid) rows.push({ label: controller.kind, value: controller.name, open: controller });
	rows.push({ label: "Pods", value: `${observed} of ${desired} exist` });
	rows.push(...conditionRows(condition), ...eventRows(events, condition?.message, time));
	return [
		{ title: "Pod creation refused", note: `Reported by the ${controller.kind}. The missing Pods have no status or logs.`, rows },
		...quotas.map((quota) => ({
			title: `ResourceQuota ${quota.object.name}`,
			note: "Used and hard from the quota status now, not when the Pod was refused.",
			rows: [
				...quota.limits.map(({ resource, used, hard, refused }) => ({
					label: resource,
					value: joined(`${used ?? NOT_REPORTED} used of ${hard ?? NOT_REPORTED}`, refused && `refused Pod asked for ${refused}`),
				})),
				{ label: "Quota", value: quota.object.name, open: quota.object },
			],
		})),
	];
}

export function autoscalerBlock({ object, min, max, current, desired, conditions, metrics }: AutoscalerStatus): DiagnosisBlock {
	return {
		title: `HorizontalPodAutoscaler ${object.name}`,
		note: "Measured use and targets from the autoscaler status and spec. They are not requests.",
		rows: [
			{ label: "Replicas", value: `${current ?? NOT_REPORTED} now · ${desired ?? NOT_REPORTED} wanted · ${min} to ${max} allowed` },
			...metrics.map(({ name, measured, target }) => ({
				label: name,
				value: `measured ${measured ?? NOT_REPORTED} · target ${target ?? NOT_REPORTED}`,
			})),
			...conditions.map((item) => ({ label: item.conditionType, value: joined(item.status, item.reason, item.message) })),
			{ label: "Autoscaler", value: object.name, open: object },
		],
	};
}

function jobBlocks(job: JobOutcome, time: Time): DiagnosisBlock[] {
	const rows: DiagnosisRow[] = [{ label: "State", value: STATES[job.state] }, ...conditionRows(job.condition)];
	rows.push({ label: "Attempts", value: `${job.failed} failed · ${job.succeeded} succeeded · ${job.active} active` });
	if (job.completions !== undefined) rows.push({ label: "Completions", value: `${job.completions} wanted` });
	if (job.backoffLimit !== undefined) rows.push({ label: "Backoff limit", value: `${job.backoffLimit}` });
	if (job.activeDeadlineSeconds !== undefined) rows.push({ label: "Deadline", value: `${job.activeDeadlineSeconds} seconds` });
	return [
		{ title: "Job outcome", note: "Attempts from the Job status, limits from its spec.", rows },
		...job.failedPods.map((pod) => ({
			title: `Failed Pod ${pod.object.name}`,
			note: "From the container states in the Pod status.",
			rows: [
				...(pod.reason ? [{ label: "Pod reason", value: pod.reason }] : []),
				...pod.containers.map((container) => ({
					label: container.init ? `${container.name} (init)` : container.name,
					value: containerText(container, time),
					open: pod.object,
					logs: { container: container.name, previous: container.previous },
				})),
				{ label: "Pod", value: pod.object.name, open: pod.object },
			],
		})),
	];
}

function containerText({ exitCode, signal, reason, finishedAt, previous }: FailedContainer, time: Time): string {
	return joined(
		`Exit code ${exitCode}`,
		signal !== undefined && `signal ${signal}`,
		reason,
		finishedAt && time(finishedAt),
		previous && "previous run",
	);
}

function cronBlock(cron: CronJobRuns, time: Time): DiagnosisBlock {
	const at = (timestamp: string | undefined) => (timestamp ? time(timestamp) : NOT_REPORTED);
	const rows: DiagnosisRow[] = [
		{ label: "Schedule", value: joined(cron.schedule, cron.timeZone, cron.suspended && "suspended") },
		{ label: "Last scheduled", value: at(cron.lastScheduleAt) },
		{ label: "Last success", value: at(cron.lastSuccessAt) },
		...cron.runs.map((run) => ({
			label: STATES[run.state],
			value: joined(run.object.name, run.reason, run.failed > 0 && `${run.failed} failed`, run.startedAt && `started ${time(run.startedAt)}`),
			open: run.object,
		})),
	];
	if (cron.olderRuns > 0) rows.push({ label: "Older Jobs", value: `${cron.olderRuns} not shown` });
	return { title: "Last runs", note: "Jobs matched by owner UID. The history limits delete older ones.", rows };
}
