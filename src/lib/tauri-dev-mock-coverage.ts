import { mockRolloutDetails, mockRolloutDiagnosis } from "./tauri-dev-mock-rollout";
import type { DeliveryTrace } from "./delivery-types";
import type { HelmReleaseList, IncidentCockpitSummary, PodLogStreamRequest, RbacInspectionSummary, ResourceDetailsFull, ResourceTopology, StreamMessage, YamlApplyPreview } from "./types";

declare global { var __kubecoveParityCoverage: string | undefined; }
let script = globalThis.__kubecoveParityCoverage ?? "base";
const pending: (() => void)[] = [];
let logSender: { streamId: string; emit: () => void } | undefined;
export function coverageNextLog(streamId: string): StreamMessage {
	return { type: "logLine", streamId, line: "2026-06-29T10:01:00Z Newest controlled line" };
}
export function registerCoverageLogStream(streamId: string, send: (message: StreamMessage) => void): void {
	if (script === "logs-stream") logSender = { streamId, emit: () => send(coverageNextLog(streamId)) };
}
export function stopCoverageLogStream(streamId: string): void {
	if (logSender?.streamId === streamId) logSender = undefined;
}
export function emitCoverageLog(): void {
	if (!logSender) throw new Error("No controlled log stream");
	logSender.emit();
}
export function configureCoverage(next: string): void {
	script = next;
	for (const release of pending.splice(0)) release();
}
export function coverageYamlPreview(forceConflicts: boolean | undefined, preview: YamlApplyPreview): YamlApplyPreview {
	if (script === "conflict" && !forceConflicts) throw { kind: "fieldManagerConflict", message: "Controlled field ownership conflict" };
	return preview;
}
// Navigating to Settings would close the inspector and discard its applied range.
export async function setLogTimezone(zone: "local" | "utc"): Promise<void> {
	const { useSettingsState } = await import("./settings");
	useSettingsState.getState().setTimestampTimezone(zone);
}
export const logPodsScripted = () => script === "logs-pods";
export function coverageLogs(request: Partial<PodLogStreamRequest>, streamId: string): StreamMessage[] | null {
	if (!script.startsWith("logs-")) return null;
	const messages: StreamMessage[] = [{ type: "started", streamId, label: "Controlled log stream" }, { type: "status", streamId, status: "connected", message: "Controlled log stream connected" }];
	if (script === "logs-failed") messages.push({ type: "error", streamId, message: "Controlled log stream failure" });
	if (script === "logs-options") {
		const selected = `${request.container} tail ${request.tailLines} since ${request.sinceSeconds ?? "any"}`;
		if (request.previous && request.container === "sidecar") {
			messages.push({ type: "error", streamId, message: "No previous instance of sidecar." });
		} else {
			const prefix = request.previous ? "Previous" : "Selected";
			const range = request.timeRange;
			const rows = range ? [
				["2026-04-04T14:15:00Z", "before rollback"],
				["2026-04-04T14:45:00Z", "first 01:45"],
				["2026-04-04T15:15:00Z", "second 01:45"],
				["2026-04-04T15:45:00Z", "after rollback"],
				["2026-06-29T10:00:00Z", selected],
				["2026-06-29T10:00:02Z", selected],
				["2026-06-29T10:00:03Z", selected],
			] : [["2026-06-29T10:00:00Z", selected]];
			for (const [stamp, message] of rows) {
				if (range && (Date.parse(stamp) < Date.parse(range.start) || Date.parse(stamp) >= Date.parse(range.end))) continue;
				const line = `${stamp} ${prefix} ${message}${range ? " in range" : ""}`;
				messages.push(request.batchLines ? { type: "logLines", streamId, lines: [line] } : { type: "logLine", streamId, line });
			}
		}
		if (request.previous || request.timeRange) messages.push({ type: "stopped", streamId });
	}
	if (script === "logs-words") messages.push({ type: "logLine", streamId, line: `2026-06-29T10:00:00Z ${"Long wrapped evidence ".repeat(40).trimEnd()}` });
	if (script === "logs-long") messages.push(
		{ type: "logLine", streamId, line: `2026-06-29T10:00:00Z ${"LongWrappedEvidence".repeat(40)}ENDOFHEADLINE` },
		{ type: "logLine", streamId, line: "2026-06-29T10:00:01Z Short line" },
		{ type: "logLine", streamId, line: `2026-06-29T10:00:02Z {"msg":"JSON row","error":"first\\nsecond","status":"ready","destination":"${"PaymentsReconciliation".repeat(12)}ENDOFFIELD","elapsed":100.0,"note":"a  b","tabbed":"cache\\twarm","counts":{"10":1,"2":1.0000000000000003,"z":0,"a":1}}` },
		{ type: "logLine", streamId, line: '2026-06-29T10:00:03Z logfmt row state="cache warm"' },
		{ type: "logLine", streamId, line: '2026-06-29T10:00:04Z {"message":"Overflow row","value":1e400,"nested":[-1e400,"1e400"]}' },
		{ type: "logLine", streamId, line: "2026-06-29T10:00:05Z request\tcompleted" },
	);
	if (script === "logs-stream") for (let index = 0; index < (request.tailLines ?? 200); index++) messages.push({ type: "logLine", streamId, line: `2026-06-29T10:00:00Z Earlier controlled line ${index + 1}` });
	return messages;
}
const commands = new Set(["get_resource_details", "list_resource_topology", "list_helm_releases", "get_helm_release_details", "list_rbac_inspection", "list_incident_cockpit", "get_kubeconfig_sources", "set_kubeconfig_env_var", "list_port_forwards", "list_pod_exec_sessions"]);
export async function beforeCoverageRead(command: string): Promise<void> {
	if (script === "start-pending-empty" && command === "start_pod_exec_session") await new Promise<void>((resolve) => pending.push(resolve));
	if (!commands.has(command)) return;
	if (script === "detail-loading" && command === "get_helm_release_details") await new Promise<void>((resolve) => pending.push(resolve));
	if (script === "enrichment-loading" && (command === "get_resource_details" || command === "list_resource_topology")) await new Promise<void>((resolve) => pending.push(resolve));
	if (script === "enrichment-failed" && (command === "get_resource_details" || command === "list_resource_topology")) throw new Error("Controlled enrichment failure");
	if (script === "startup-failed" && command === "get_kubeconfig_sources") throw new Error("Controlled source read failure");
	if (script === "loading" && command !== "get_kubeconfig_sources") await new Promise<void>((resolve) => pending.push(resolve));
	if (script === "failed") throw new Error("Controlled inspection failure");
}
export function coverageHelm(data: HelmReleaseList): HelmReleaseList {
	if (script === "empty") return { ...data, releases: [] };
	if (script === "partial") return { ...data, warnings: ["Controlled Helm storage warning"] };
	return data;
}
export function coverageRbac(data: RbacInspectionSummary): RbacInspectionSummary {
	if (script === "many") {
		const role = data.roles[0];
		if (!role) throw new Error("RBAC fixture needs a template Role");
		return { ...data, roles: Array.from({ length: 51 }, (_, index) => ({ ...role, name: `coverage-role-${String(index + 1).padStart(3, "0")}` })) };
	}
	if (script === "empty") return { ...data, roles: [], clusterRoles: [], roleBindings: [], clusterRoleBindings: [], serviceAccounts: [] };
	if (script === "partial") return { ...data, warnings: ["Controlled RBAC coverage warning"] };
	return data;
}
export function coverageIncidents(data: IncidentCockpitSummary): IncidentCockpitSummary {
	if (script === "attention-only") return { ...data, items: data.items.map((item): IncidentCockpitSummary["items"][number] => ({ ...item, severity: "attention" })) };
	if (script === "empty") return { ...data, items: [] };
	if (script === "partial") return { ...data, warnings: ["Controlled incident coverage warning"] };
	return data;
}
/** "pod-replaced" and "pod-gone" change the Pod behind a name while a session is open. The rollout scripts change the rollout's Pod. */
export function coverageDetails(details: ResourceDetailsFull): ResourceDetailsFull {
	if (details.summary.kind !== "Pod") return details;
	if (script === "pod-gone") throw { kind: "notFound", message: "Controlled missing Pod" };
	if (script === "pod-replaced") return { ...details, summary: { ...details.summary, uid: "mock-replacement-uid" }, metadata: { ...details.metadata, uid: "mock-replacement-uid" } };
	return mockRolloutDetails(details, script);
}
export function coverageTopology(data: ResourceTopology): ResourceTopology {
	if (script === "partial") return { ...data, warnings: ["Controlled topology warning"] };
	return data;
}
export function coverageSessions<Item extends { kubeconfigSourceKey?: string }>(items: Item[]): Item[] {
	if (script === "empty" || script === "stop-pending-empty" || script === "start-pending-empty") return [];
	if (script === "foreign") return items.map((item) => ({ ...item, kubeconfigSourceKey: "foreign-coverage-source" }));
	return items;
}
export function coverageStopForward(id: string, sessions: { id: string }[]): void {
	if (script !== "stop-failed") return;
	if (!sessions.some((session) => session.id === id)) throw new Error("Unknown controlled forward");
	throw new Error("Controlled stop failure");
}
/** "stop-failed" refuses exec stops and "stop-pending" holds them until the next script. */
export async function coverageStopExec(): Promise<void> {
	if (script === "stop-failed") throw new Error("Controlled stop failure");
	if (script === "stop-pending" || script === "stop-pending-empty") await new Promise<void>((resolve) => pending.push(resolve));
}
export const coverageRollout = (args: Parameters<typeof mockRolloutDiagnosis>[0]) => mockRolloutDiagnosis(args, script);

/** `rollout-denied` stops on an image pull, `rollout-not-ready` never becomes ready and `rollout-recovered` finishes in `mockRolloutDiagnosis`, so the same rollout's delivery says so. */
export function coverageDelivery(trace: DeliveryTrace): DeliveryTrace {
	if (trace.target.namespace !== "operations") return trace;
	if (script === "rollout-recovered") return recoveredDelivery(trace);
	if (script === "rollout-not-ready") return notReadyDelivery(trace);
	if (script !== "rollout-denied") return trace;
	return JSON.parse(JSON.stringify(trace).replaceAll("CrashLoopBackOff", "ImagePullBackOff"));
}
/** The container of the new revision runs, so only the Deployment's own condition says why it failed. */
function notReadyDelivery(trace: DeliveryTrace): DeliveryTrace {
	if (trace.state !== "failed") return trace;
	const { object } = trace.workloads[0];
	const message = `Deployment ${object.name} exceeded its progress deadline`;
	return {
		...trace,
		summary: trace.summary.replace(/Deployment \S+ did not roll out: .*$/, `${message}.`),
		controllers: trace.controllers.map((controller) => ({
			...controller,
			blockers: controller.blockers.map((blocker) => blocker.kind !== "rollout" ? blocker : {
				...blocker,
				message,
				evidence: blocker.evidence.map((evidence) => ({ ...evidence, object, field: "status.conditions[Progressing]" })),
				inspect: object,
			}),
		})),
		workloads: trace.workloads.map((workload) => ({
			...workload,
			pods: workload.pods.map((pod) => pod.revision !== "current" ? pod : {
				...pod,
				containers: pod.containers.map((container) => ({ ...container, reason: undefined })),
			}),
		})),
	};
}
/** The new revision runs and nothing of the previous one is left. */
function recoveredDelivery(trace: DeliveryTrace): DeliveryTrace {
	if (trace.state !== "failed") return trace;
	return {
		...trace,
		state: "delivered",
		summary: "Deployment operations runs registry.example.test/operations:2.4.0. Kustomization operations last applied main@sha1:82ca371.",
		controllers: trace.controllers.map((controller) => ({ ...controller, blockers: [] })),
		workloads: trace.workloads.map((workload) => ({
			...workload,
			rollout: "complete",
			pods: workload.pods.filter((pod) => pod.revision === "current").map((pod) => ({
				...pod,
				ready: true,
				containers: pod.containers.map((container) => ({ ...container, ready: true, reason: undefined })),
			})),
		})),
	};
}
