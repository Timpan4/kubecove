/**
 * Historical metrics and cost from external providers (ADRs 0052 and 0053).
 *
 * A missing sample, interval or price is `null` or a gap. Never show one as zero.
 */

export type ExternalProviderKind = "prometheus" | "openCost";

/** Through the Kubernetes Service proxy with the user's own identity, or directly. */
export type ExternalProviderEndpoint =
	| { type: "serviceProxy"; namespace: string; service: string; port: number; scheme: "http" | "https"; pathPrefix?: string }
	| { type: "url"; baseUrl: string };

/** A provider behind the Service proxy always has `none`. */
export type ExternalProviderAuth = "none" | "bearerToken" | "basic";

export interface ExternalProviderProfile {
	id: string;
	name: string;
	kind: ExternalProviderKind;
	clusterContext: string;
	endpoint: ExternalProviderEndpoint;
	auth: ExternalProviderAuth;
	credentialStored: boolean;
	/** Label matchers of every query, for a provider that holds several clusters. */
	clusterLabels: Record<string, string>;
	/** Set by the server operator. It cannot be changed or removed here. */
	managed: boolean;
}

export interface ExternalProviderListRequest {
	clusterContext: string;
	kubeconfigEnvVar?: string;
}

export interface ExternalProviderList {
	providers: ExternalProviderProfile[];
	/** False on a server, where only the operator can register a URL. */
	urlAllowed: boolean;
}

/** `secret` is sent once and never returned. A changed URL, sign-in or username needs it again. */
export interface ExternalProviderSaveRequest {
	/** Absent for a new provider. */
	id?: string;
	name: string;
	kind: ExternalProviderKind;
	clusterContext: string;
	endpoint: ExternalProviderEndpoint;
	auth?: ExternalProviderAuth;
	username?: string;
	secret?: string;
	clusterLabels?: Record<string, string>;
	kubeconfigEnvVar?: string;
}

export interface ExternalProviderRequest {
	providerId: string;
	clusterContext: string;
	kubeconfigEnvVar?: string;
}

export type ExternalProviderState = "reachable" | "denied" | "unreachable" | "incompatible";

export interface ExternalProviderCheck {
	state: ExternalProviderState;
	version?: string;
	message: string;
}

/** `oomKills` is 1 while the last stop was an OOM kill. `restarts` is the running total. */
export type MetricTemplate = "cpuUsage" | "cpuThrottling" | "memoryWorkingSet" | "oomKills" | "restarts";

export interface MetricTarget {
	kind: string;
	namespace: string;
	name: string;
}

/** Times are whole seconds since the Unix epoch. */
export interface MetricWindow {
	start: number;
	end: number;
	stepSeconds: number;
}

export interface MetricHistoryRequest {
	providerId: string;
	clusterContext: string;
	target: MetricTarget;
	templates: MetricTemplate[];
	window: MetricWindow;
	kubeconfigEnvVar?: string;
}

/** `value` is null where the provider has no sample. Break the line there. */
export interface MetricPoint {
	time: number;
	value: number | null;
}

export interface MetricSeries {
	pod: string;
	container?: string;
	/** One point for each step of the window, in order. */
	points: MetricPoint[];
	/**
	 * The sum of the requests of all Pods of the target, in the metric's unit. It is the same on every
	 * series and is not the request of this container. It is today's value: past samples may have run
	 * under another one. Only CPU use and memory have it, and only when every container has a request.
	 */
	request?: number;
	/** The same sum of the limits. */
	limit?: number;
}

export type MetricUnit = "cores" | "bytes" | "ratio" | "count";

/** `noData` means the provider knows no such series. That is not zero. */
export type MetricCoverage = "complete" | "partial" | "noData" | "denied" | "timedOut" | "failed";

export interface MetricHistoryResult {
	template: MetricTemplate;
	unit: MetricUnit;
	coverage: MetricCoverage;
	message?: string;
	series: MetricSeries[];
	/** More series matched than the limit allows. */
	truncated: boolean;
}

export interface MetricHistory {
	providerId: string;
	providerName: string;
	target: MetricTarget;
	/** The window that was queried, after the limits were applied. */
	window: MetricWindow;
	/** The Pods that were asked for, from Kubernetes with the user's own access. */
	pods: string[];
	/** What the Pod list leaves out, such as Pods that were replaced. */
	message?: string;
	results: MetricHistoryResult[];
}

export type CostGrouping = "namespace" | "workload";

export interface CostAllocationRequest {
	providerId: string;
	clusterContext: string;
	/** Empty means the whole cluster, which needs `list pods` in every namespace. */
	namespaces: string[];
	grouping: CostGrouping;
	/** The object the cost is shown for. The answer then names its owners. It filters no rows. */
	workload?: MetricTarget;
	start: number;
	end: number;
	kubeconfigEnvVar?: string;
}

export interface CostAllocationRow {
	namespace?: string;
	workloadKind?: string;
	workloadName?: string;
	cpuCoreHours: number | null;
	memoryByteHours: number | null;
	/** Null when the provider gave no price. */
	cost: number | null;
	/** The part of the window the provider had data for, from 0 to 1. */
	covered: number | null;
}

export interface CostGap {
	start: number;
	end: number;
	message: string;
}

export interface CostAllocation {
	providerId: string;
	providerName: string;
	coverage: MetricCoverage;
	message?: string;
	/** ISO 4217, when the provider reports it. */
	currency?: string;
	method?: string;
	start: number;
	end: number;
	rows: CostAllocationRow[];
	/** Belongs to the whole cluster, so it is null when the request names namespaces. */
	idleCost: number | null;
	gaps: CostGap[];
	/**
	 * The controllers above the requested `workload`, nearest first. A row of one of them is the cost
	 * of that controller with all its Pods, never of the object itself.
	 */
	owners?: CostWorkload[];
	/** Why an owner could not be read, so that `owners` can miss the workload at its end. */
	ownersMessage?: string;
}

export interface CostWorkload {
	kind: string;
	name: string;
}
