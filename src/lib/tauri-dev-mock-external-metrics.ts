import type {
	CostAllocation,
	CostAllocationRequest,
	CostAllocationRow,
	ExternalProviderCheck,
	ExternalProviderList,
	ExternalProviderProfile,
	ExternalProviderRequest,
	ExternalProviderSaveRequest,
	MetricHistory,
	MetricHistoryRequest,
	MetricHistoryResult,
	MetricSeries,
	MetricTemplate,
	MetricUnit,
} from "./external-metrics-types";

// Historical metrics and cost from external providers (`e2e/parity/scenarios/external-metrics.json`).
// Texts read as `commands/external_metrics` writes them.

export const EXTERNAL_METRICS_STATES = [
	/** No provider is registered. This is also the state without a script. */
	"none",
	"complete",
	/** The provider has no samples for part of the window. */
	"gaps",
	"no-data",
	"timeout",
	/** The provider refuses the identity. Kubernetes still allows the Pods. */
	"denied",
	/** Kubernetes refuses the Pods, so the provider is never asked. */
	"pods-denied",
	"incompatible",
	/** A server session: only the operator registers a URL, and its provider cannot be changed. */
	"server",
	"cost-missing-interval",
	"cost-without-prices",
	/** Kubernetes refuses the ReplicaSet of a Pod, so its Deployment is not known. */
	"cost-owner-denied",
] as const;
export type ExternalMetricsMockState = (typeof EXTERNAL_METRICS_STATES)[number];

let state: ExternalMetricsMockState = "none";
let providers: ExternalProviderProfile[] = [];
let sequence = 0;
let queries = 0;

const prometheus = (clusterContext: string): ExternalProviderProfile => ({
	id: "mock-prometheus", name: "Prometheus", kind: "prometheus", clusterContext,
	endpoint: { type: "serviceProxy", namespace: "monitoring", service: "prometheus-operated", port: 9090, scheme: "http" },
	auth: "none", credentialStored: false, clusterLabels: {}, managed: false,
});
const openCost = (clusterContext: string): ExternalProviderProfile => ({
	id: "mock-opencost", name: "OpenCost", kind: "openCost", clusterContext,
	endpoint: { type: "serviceProxy", namespace: "opencost", service: "opencost", port: 9003, scheme: "http" },
	auth: "none", credentialStored: false, clusterLabels: {}, managed: false,
});

export function configureExternalMetrics(next: ExternalMetricsMockState, clusterContext = "mock-dev"): void {
	state = next;
	queries = 0;
	sequence = 0;
	providers = next === "none" ? [] : [prometheus(clusterContext), openCost(clusterContext)];
	if (next === "server") {
		providers = [{ ...prometheus(clusterContext), name: "Shared metrics", endpoint: { type: "url", baseUrl: "https://metrics.example.test" }, auth: "bearerToken", credentialStored: true, clusterLabels: { cluster: "dev" }, managed: true }];
	}
}

/** History and cost queries since the last setup. Opening a resource must not send one. */
export const externalMetricsQueries = () => queries;

const validation = (message: string) => ({ kind: "validation", message });

function provider({ providerId, clusterContext }: Pick<ExternalProviderRequest, "providerId" | "clusterContext">): ExternalProviderProfile {
	const found = providers.find(({ id, clusterContext: context }) => id === providerId && context === clusterContext);
	if (!found) throw { kind: "notFound", message: "This metrics provider is no longer registered." };
	return found;
}

export function externalProvidersMock(clusterContext: string): ExternalProviderList {
	return { providers: providers.filter((candidate) => candidate.clusterContext === clusterContext), urlAllowed: state !== "server" };
}

export function saveExternalProviderMock(request: ExternalProviderSaveRequest): ExternalProviderProfile {
	const { id, name, kind, clusterContext, endpoint, auth = "none", secret, clusterLabels = {} } = request;
	const previous = providers.find((candidate) => candidate.id === id);
	if (previous?.managed) throw { kind: "unsupportedOperation", message: "The server operator manages this provider." };
	if (endpoint.type === "url" && state === "server") throw { kind: "unsupportedOperation", message: "Only the server operator can register a URL." };
	if (endpoint.type === "serviceProxy" && auth !== "none") throw validation("A provider behind the Kubernetes Service proxy cannot have its own credential.");
	const credentialStored = auth !== "none" && (Boolean(secret) || Boolean(previous?.credentialStored));
	if (auth !== "none" && !credentialStored) throw validation("Enter the credential for this provider.");
	const saved: ExternalProviderProfile = { id: id ?? `mock-provider-${++sequence}`, name: name.trim(), kind, clusterContext, endpoint, auth, credentialStored, clusterLabels, managed: false };
	providers = previous ? providers.map((candidate) => candidate === previous ? saved : candidate) : [...providers, saved];
	return saved;
}

export function removeExternalProviderMock(request: ExternalProviderRequest): null {
	const found = provider(request);
	if (found.managed) throw { kind: "unsupportedOperation", message: "The server operator manages this provider." };
	providers = providers.filter((candidate) => candidate !== found);
	return null;
}

export function checkExternalProviderMock(request: ExternalProviderRequest): ExternalProviderCheck {
	const { kind } = provider(request);
	switch (state) {
		case "denied": return { state: "denied", message: "The provider refused the request (403)." };
		case "timeout": return { state: "unreachable", message: "The provider did not answer within 15 seconds." };
		case "incompatible": return { state: "incompatible", message: kind === "prometheus" ? "The answer is not from the Prometheus HTTP API." : "The answer is not from the OpenCost allocation API." };
		default: return { state: "reachable", ...(kind === "prometheus" && { version: "3.5.0" }), message: "The provider answered as expected." };
	}
}

const UNITS = { cpuUsage: "cores", cpuThrottling: "ratio", memoryWorkingSet: "bytes", oomKills: "count", restarts: "count" } satisfies Record<MetricTemplate, MetricUnit>;
/** Repeats backwards from the end of the window, so the last sample is always the first value. */
const SAMPLES = {
	cpuUsage: [0.25, 0.22, 0.18, 0.21, 0.3, 0.27],
	cpuThrottling: [0.12, 0.1, 0.04, 0.08],
	memoryWorkingSet: [201_326_592, 199_229_440, 192_937_984, 188_743_680],
	oomKills: [1],
	restarts: [2],
} satisfies Record<MetricTemplate, number[]>;
/** For each Pod. The backend sends the sum of all Pods on every series. */
const POD_BOUNDS = {
	cpuUsage: { request: 0.25, limit: 0.5 },
	memoryWorkingSet: { request: 134_217_728, limit: 268_435_456 },
	cpuThrottling: undefined,
	oomKills: undefined,
	restarts: undefined,
} satisfies Record<MetricTemplate, { request: number; limit: number } | undefined>;
const NOW = "Only Pods that exist now are included.";
const REPLACED = `${NOW} Samples of replaced Pods are not shown.`;
const SAME_NAME = `${NOW} Samples are found by Pod name, so those of an earlier Pod with the same name are included.`;

function podsOf({ kind, name }: MetricHistoryRequest["target"]): string[] {
	if (kind === "StatefulSet") return [`${name}-0`];
	return kind === "Pod" ? [name] : [`${name}-7d9c9b7f8d-k2r9p`, `${name}-7d9c9b7f8d-x4m8v`];
}

function historyResult(template: MetricTemplate, pods: string[], { start, end, stepSeconds }: MetricHistoryRequest["window"]): MetricHistoryResult {
	const empty = { template, unit: UNITS[template], series: [], truncated: false };
	switch (state) {
		case "no-data": return { ...empty, coverage: "noData", message: "The provider has no samples for these Pods in this window. This does not mean zero." };
		case "timeout": return { ...empty, coverage: "timedOut", message: "The provider did not answer within 15 seconds." };
		case "denied": return { ...empty, coverage: "denied", message: "The provider refused the request (403)." };
		case "incompatible": return { ...empty, coverage: "failed", message: "The answer is not from the Prometheus HTTP API." };
	}
	if (template === "oomKills") return { ...empty, coverage: "noData", message: "The provider has no OOM kill for these Pods, or does not collect this metric." };
	const steps = Math.floor((end - start) / stepSeconds) + 1;
	const samples = SAMPLES[template];
	// The middle sixth of the window is missing.
	const missing = (index: number) => state === "gaps" && index >= Math.floor(steps * 5 / 12) && index < Math.floor(steps * 7 / 12);
	// In "gaps" a container has no request or limit, so there is no sum.
	const perPod = state === "gaps" ? undefined : POD_BOUNDS[template];
	const bounds = perPod && { request: perPod.request * pods.length, limit: perPod.limit * pods.length };
	const series: MetricSeries[] = pods.map((pod) => ({
		pod,
		container: "app",
		...bounds,
		points: Array.from({ length: steps }, (_, index) => ({
			time: start + index * stepSeconds,
			value: missing(index) ? null : samples[(steps - 1 - index) % samples.length] ?? null,
		})),
	}));
	return state === "gaps"
		? { ...empty, series, coverage: "partial", message: "Some steps have no sample." }
		: { ...empty, series, coverage: "complete" };
}

export function metricHistoryMock({ target, templates, window, ...request }: MetricHistoryRequest): MetricHistory {
	const { id, name } = provider(request);
	queries += 1;
	if (state === "pods-denied") throw { kind: "forbidden", message: `Kubernetes denied list pods in namespace ${target.namespace}, so no metrics were requested.` };
	const pods = podsOf(target);
	return {
		providerId: id, providerName: name, target, window, pods,
		...(target.kind !== "Pod" && { message: target.kind === "StatefulSet" ? SAME_NAME : REPLACED }),
		results: templates.map((template) => historyResult(template, pods, window)),
	};
}

const GIB = 1_073_741_824;
const COSTS: (Required<Pick<CostAllocationRow, "namespace" | "workloadKind" | "workloadName">> & { cpu: number; memory: number; cost: number })[] = [
	{ namespace: "payments", workloadKind: "Deployment", workloadName: "payments-api", cpu: 36, memory: 72 * GIB, cost: 1.62 },
	{ namespace: "payments", workloadKind: "Deployment", workloadName: "payments-worker", cpu: 12, memory: 24 * GIB, cost: 0.54 },
	{ namespace: "platform", workloadKind: "Deployment", workloadName: "metrics-gateway", cpu: 6, memory: 12 * GIB, cost: 0.27 },
];

/** The mock's Pods with a ReplicaSet and a Deployment above them. */
const PAYMENTS_PODS = ["payments-api-7d9c9b7f8d-k2r9p", "payments-api-7d9c9b7f8d-x4m8v"];
function ownersOf(workload: CostAllocationRequest["workload"]): Pick<CostAllocation, "owners" | "ownersMessage"> {
	if (workload?.kind !== "Pod" || workload.namespace !== "payments" || !PAYMENTS_PODS.includes(workload.name)) return {};
	const set = { kind: "ReplicaSet", name: "payments-api-7d9c9b7f8d" };
	return state === "cost-owner-denied"
		? { owners: [set], ownersMessage: `Owner ReplicaSet ${set.name}: you have no permission.` }
		: { owners: [set, { kind: "Deployment", name: "payments-api" }] };
}

export function costAllocationMock({ namespaces, grouping, workload, start, end, ...request }: CostAllocationRequest): CostAllocation {
	const { id, name } = provider(request);
	queries += 1;
	const base = { providerId: id, providerName: name, start, end, rows: [], idleCost: null, gaps: [] };
	switch (state) {
		case "no-data": return { ...base, coverage: "noData", message: "The provider has no allocation for this window. This does not mean zero cost." };
		case "timeout": return { ...base, coverage: "timedOut", message: "The provider did not answer within 15 seconds." };
		case "denied": return { ...base, coverage: "denied", message: "The provider refused the request (403)." };
		case "incompatible": return { ...base, coverage: "failed", message: "The answer is not from the OpenCost allocation API." };
	}
	const interval = state === "cost-missing-interval";
	const priced = state !== "cost-without-prices";
	const chosen = COSTS.filter(({ namespace }) => !namespaces.length || namespaces.includes(namespace));
	const groups = grouping === "workload" ? chosen.map((row) => [row]) : [...Map.groupBy(chosen, ({ namespace }) => namespace).values()];
	const rows = groups.map((group): CostAllocationRow => {
		const [{ namespace, workloadKind, workloadName }] = group;
		const total = (field: "cpu" | "memory" | "cost") => group.reduce((sum, row) => sum + row[field], 0);
		return {
			namespace, ...(grouping === "workload" && { workloadKind, workloadName }),
			cpuCoreHours: total("cpu"), memoryByteHours: total("memory"),
			cost: priced ? total("cost") : null, covered: interval ? 0.75 : 1,
		};
	});
	const quarter = Math.floor((end - start) / 4);
	return {
		...base, rows, ...ownersOf(workload),
		coverage: interval || !priced ? "partial" : "complete",
		...(interval && { message: "Part of the window has no allocation data. Costs cover only the rest." }),
		...(!priced && { message: "The provider reported use without a price, so no cost is shown." }),
		method: "OpenCost charges each workload for the larger of its requests and its use.",
		idleCost: priced && !namespaces.length ? 0.81 : null,
		gaps: interval ? [{ start: start + quarter, end: start + 2 * quarter, message: "No allocation data for this interval." }] : [],
	};
}

interface ExternalMetricsArgs { request?: object }

export const externalMetricsHandlers = {
	// SAFETY: only this command's typed wrapper invokes it, with its complete request.
	list_external_providers: ({ request }: ExternalMetricsArgs) => externalProvidersMock((request as ExternalProviderRequest).clusterContext),
	// SAFETY: only this command's typed wrapper invokes it, with its complete request.
	save_external_provider: ({ request }: ExternalMetricsArgs) => saveExternalProviderMock(request as ExternalProviderSaveRequest),
	// SAFETY: only this command's typed wrapper invokes it, with its complete request.
	remove_external_provider: ({ request }: ExternalMetricsArgs) => removeExternalProviderMock(request as ExternalProviderRequest),
	// SAFETY: only this command's typed wrapper invokes it, with its complete request.
	check_external_provider: ({ request }: ExternalMetricsArgs) => checkExternalProviderMock(request as ExternalProviderRequest),
	// SAFETY: only this command's typed wrapper invokes it, with its complete request.
	get_metric_history: ({ request }: ExternalMetricsArgs) => metricHistoryMock(request as MetricHistoryRequest),
	// SAFETY: only this command's typed wrapper invokes it, with its complete request.
	get_cost_allocation: ({ request }: ExternalMetricsArgs) => costAllocationMock(request as CostAllocationRequest),
};
