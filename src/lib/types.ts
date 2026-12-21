import type { CredentialFailure } from "./credential-failure";

export interface ClusterContext {
	name: string;
	isCurrent: boolean;
}

type JsonPrimitive = boolean | number | string | null;
export type JsonValue = JsonPrimitive | JsonObject | JsonValue[];
export interface JsonObject {
	[key: string]: JsonValue | undefined;
}
export interface NamespaceSummary {
	name: string;
	age: string;
	createdAt?: string;
}

export interface GitOpsOwnerSummary {
	provider: "argo" | "flux" | string;
	kind: string;
	name: string;
	namespace?: string | null;
	confidence: "metadata" | "label" | "inventory" | string;
	provenance?: string;
	partial?: boolean;
}

export interface ResourceSummary {
	kind: string;
	cluster: string;
	name: string;
	namespace: string | null;
	age: string;
	apiVersion?: string;
	group?: string;
	version?: string;
	plural?: string;
	namespaced?: boolean;
	dynamic?: boolean;
	health: ResourceHealth;
	healthAssessment?: import("./health-types").HealthAssessment | null;
	createdAt?: string;
	status?: string;
	ready?: string;
	restarts?: number;
	ownerRef?: string;
	uid?: string;
	controllerOwner?: { apiVersion: string; kind: string; name: string; uid: string };
	argoApp?: string;
	helmRelease?: string;
	gitOpsOwnershipPartial?: boolean;
	gitOpsOwner?: GitOpsOwnerSummary;
	metrics?: ResourceMetricSummary;
}

export type ResourceListRequest =
	| {
			kind: string;
			namespace?: string;
			resourceKind?: never;
	  }
	| {
			resourceKind: DiscoveredResourceKind;
			namespace?: string;
			kind?: never;
	  };

export type { ResourceListVersion, ResourceScopeFailure, ResourceScopeResult, VersionedList } from "./resource-scope-types";

export interface DeploymentRevision {
	name: string;
	revision?: number;
	changeCause?: string;
	createdAt?: string;
	podTemplateYaml: string;
}

export interface StatefulSetRevisions {
	currentRevision: string | null;
	updateRevision: string | null;
	revisions: StatefulSetRevision[];
	truncated: boolean;
	forbidden: boolean;
}

export interface StatefulSetRevision {
	name: string;
	revision: string | null;
	createdAt: string | null;
	images: string | null;
}

export interface ResourceContainerPort {
	container: string;
	port: number;
	name?: string | null;
	protocol: string;
}

export interface ResourceDetailSection {
	title: string;
	rows: { label: string; value: string }[];
}

export interface ResourceDetailsFull {
	summary: ResourceSummary;
	yaml: string;
	metadata: JsonObject;
	status?: JsonObject;
	detailSections?: ResourceDetailSection[];
	containerPorts?: ResourceContainerPort[];
}

export type {
	CancelBackendRequestsResult,
	CancellableRequest,
	CancelWorkspaceRequestsResult,
} from "./cancellation-types";

export type {
	ClusterOperationResult,
	ClusterOperationTarget,
	ResourceActionConfirmation,
	ResourceActionContainer,
	ResourceActionController,
	ResourceActionEdits,
	ResourceActionKind,
	ResourceActionPermission,
	ResourceActionPreview,
	ResourceActionRequest,
	ResourceActionRevision,
	ResourceActionState,
	ResourceActionStateRequest,
	ResourceContainerEdit,
	ResourceEnvEdit,
} from "./operations-types";

type ResourceHealth =
	| "healthy"
	| "attention"
	| "degraded"
	| "restarted"
	| "unknown";

export type TopologyHealth = ResourceHealth;

export type TopologyMode = "ownership" | "networkFlow";
export type TopologyRelation =
	| "owns"
	| "creates"
	| "routesTo"
	| "selects"
	| "targets";

export interface TopologyReference {
	target: string;
	usage: "environment" | "files" | "service" | "storage" | "imagePull";
}

export interface TopologyNode {
	references?: TopologyReference[];
	id: string;
	kind: string;
	name: string;
	namespace: string | null;
	status?: string | null;
	health: TopologyHealth;
	portHints?: string[];
	metrics?: ResourceMetricSummary;
	selectable: boolean;
	deploymentRevision?: number;
	summary: ResourceSummary;
}

export interface TopologyEdge {
	id: string;
	source: string;
	target: string;
	relation: TopologyRelation;
}

export interface ResourceTopology {
	nodes: TopologyNode[];
	edges: TopologyEdge[];
	warnings: string[];
}

export interface ResourceEventSummary {
	eventType: string;
	reason: string;
	message: string;
	count: number;
	lastSeen: string;
	lastSeenAt?: string;
	source: string;
	namespace: string | null;
}

export type IncidentSeverity =
	| "degraded"
	| "attention"
	| "restarted"
	| "warning";

type IncidentSignalState = "active" | "resolved" | "historical";

interface IncidentSignalSummary {
	kind: string;
	label: string;
	message: string;
	source: string;
	state?: IncidentSignalState;
	lastSeenAt?: string;
}

export interface IncidentCockpitItem {
	resource: ResourceSummary;
	severity: IncidentSeverity;
	state?: IncidentSignalState;
	signals: IncidentSignalSummary[];
	warningEventCount: number;
	latestSignalAt?: string;
	latestWarningEvent?: ResourceEventSummary;
}

export interface IncidentCockpitSummary {
	cluster: string;
	generatedAt: string;
	requestedScope: ResourceListRequest[];
	items: IncidentCockpitItem[];
	warnings: string[];
}

export interface DiscoveredResourceKind {
	group: string;
	version: string;
	apiVersion: string;
	kind: string;
	plural: string;
	shortNames?: string[];
	namespaced: boolean;
}

export interface WatchResourceKind {
	kind: string;
	group?: string;
	version?: string;
	apiVersion?: string;
	plural?: string;
	namespaced?: boolean;
}

export interface WatchResourceKey {
	resourceKind: WatchResourceKind;
	namespace?: string;
}

/** A watch key and the list version of the rows the view shows for it. Without a version the watch replays every object first. */
export interface ResourceWatchStart extends WatchResourceKey {
	resourceVersion?: string;
}

export interface LogTimeRange {
	/** Inclusive RFC 3339 start and exclusive end. */
	start: string;
	end: string;
}

export interface PodLogStreamRequest {
	previous?: boolean;
	batchLines?: boolean;
	clusterContext: string;
	kubeconfigEnvVar?: string;
	namespace: string;
	podName: string;
	container?: string;
	tailLines?: number;
	sinceSeconds?: number;
	timeRange?: LogTimeRange;
}

export interface AggregatedLogStreamRequest {
	batchLines?: boolean;
	clusterContext: string;
	kubeconfigEnvVar?: string;
	namespace: string;
	targetKind: "Deployment" | "StatefulSet" | "Service";
	targetName: string;
	tailLines?: number;
	sinceSeconds?: number;
	timeRange?: LogTimeRange;
}

export interface LogLineSource {
	podName: string;
	container?: string;
}

export type PortForwardScheme = "http" | "https";

export interface PortForwardRequest {
	browserScheme?: PortForwardScheme;
	clusterContext: string;
	kubeconfigEnvVar?: string;
	namespace: string;
	targetKind?: "Pod" | "Service";
	targetName?: string;
	podName?: string;
	remotePort: number;
	localPort?: number;
}

// "error" keeps listening; "stopped" means the listener gave up and needs a restart.
export type PortForwardSessionStatus =
	| "listening"
	| "reconnecting"
	| "connected"
	| "error"
	| "stopped";

export interface PortForwardSessionSummary {
	browserScheme?: PortForwardScheme;
	id: string;
	clusterContext: string;
	kubeconfigEnvVar?: string;
	kubeconfigSourceKey?: string;
	kubeconfigSourceLabel?: string;
	namespace: string;
	targetKind: "Pod" | "Service" | string;
	targetName: string;
	podName: string;
	remotePort: number;
	resolvedPodName: string;
	resolvedPodPort: number;
	localPort: number;
	localAddress: string;
	localUrl: string;
	status: PortForwardSessionStatus;
	startedAt: string;
	lastError?: string;
}

interface PodExecConfirmation {
	acknowledged: boolean;
	target: string;
	command: string;
}

export interface PodExecTerminalSize {
	cols: number;
	rows: number;
}

export interface PodExecSessionRequest {
	clusterContext: string;
	kubeconfigEnvVar?: string;
	namespace: string;
	podName: string;
	container?: string;
	command: string[];
	stdin: boolean;
	tty: boolean;
	terminalSize: PodExecTerminalSize;
	confirmation: PodExecConfirmation;
}

export type PodExecSessionStatus =
	| "starting"
	| "connecting"
	| "running"
	| "exited"
	| "error";

export interface PodExecSessionSummary {
	id: string;
	clusterContext: string;
	kubeconfigEnvVar?: string;
	kubeconfigSourceKey?: string;
	kubeconfigSourceLabel?: string;
	namespace: string;
	podName: string;
	container?: string;
	command: string[];
	stdin: boolean;
	tty: boolean;
	terminalCols: number;
	terminalRows: number;
	status: PodExecSessionStatus;
	startedAt: string;
	finishedAt?: string;
	exitCode?: number;
	lastError?: string;
}

export interface LiveSessionCleanupRequest {
	allowedClusterContexts: string[];
	kubeconfigSourceKey: string;
}

export interface LiveSessionCleanupResult {
	stoppedPortForwardIds: string[];
	stoppedPodExecIds: string[];
	stoppedPortForwards: number;
	stoppedPodExecSessions: number;
}

interface KubeconfigPathEntry {
	path: string;
}

interface KubeconfigSourceWarning {
	source: string;
	path?: string;
	message: string;
}

export interface KubeconfigSourcesSummary {
	kubeconfigEnvVar: string;
	paths: KubeconfigPathEntry[];
	sourceKey: string;
	sourceLabel: string;
	showSourceLabels: boolean;
	warnings: KubeconfigSourceWarning[];
}

export type {
	BackendDiagnosticEvent,
	BackendDiagnosticField,
	BackendDiagnosticStatus,
} from "./diagnostics-types";

export type PodExecSessionMessage =
	| {
			type: "started";
			sessionId: string;
			summary: PodExecSessionSummary;
	  }
	| {
			type: "status";
			sessionId: string;
			status: PodExecSessionStatus;
			message: string;
	  }
	| {
			type: "output";
			sessionId: string;
			stream: "stdout" | "stderr" | "terminal" | string;
			data: string;
	  }
	| { type: "error"; sessionId: string; message: string }
	| {
			type: "exited";
			sessionId: string;
			exitCode?: number;
			reason?: string;
			message?: string;
	  }
	| { type: "stopped"; sessionId: string };

interface WatchResourceTarget {
	cluster: string;
	kind: string;
	namespace?: string | null;
	name?: string | null;
}

/** A figure is null when the platform does not report it or a group total would be partial. */
export interface AppUsageMemory {
	wssBytes: number | null;
	rssBytes: number | null;
	pssBytes: number | null;
}

export interface AppUsageMetricsBreakdown {
	label: string;
	description: string;
	cpuPercent: number;
	memory: AppUsageMemory;
	processCount: number;
	children: AppUsageMetricsBreakdown[];
}

export interface AppUsageMetrics {
	cpuPercent: number;
	memory: AppUsageMemory;
	/** Interval covered by Linux WSS; null when WSS is not an interval measurement. */
	workingSetWindowMs: number | null;
	processCount: number;
	sampledAt: string;
	breakdown: AppUsageMetricsBreakdown[];
}

type ResourceMetricsAvailabilityStatus =
	| "available"
	| "unavailable"
	| "forbidden"
	| "noSamples";

export interface ResourceMetricsAvailability {
	status: ResourceMetricsAvailabilityStatus;
	message?: string;
}

export interface ResourceMetricSummary {
	kind: string;
	cluster: string;
	name: string;
	namespace: string | null;
	cpuMillicores?: number;
	memoryBytes?: number;
	sampledAt?: string;
	sourcePods: string[];
}

export interface ResourceMetricsSummary {
	cluster: string;
	availability: ResourceMetricsAvailability;
	pods: ResourceMetricSummary[];
	nodes: ResourceMetricSummary[];
	workloads: ResourceMetricSummary[];
	warnings: string[];
}

// "forbidden" streams stay stopped; readable data refreshes by polling instead.
export type StreamStatus = "connected" | "reconnecting" | "forbidden";

// Older remote servers send one log line per message.
interface LegacyLogLineMessage {
	type: "logLine";
	streamId: string;
	line: string;
	source?: LogLineSource;
}

export type StreamMessage =
	| LegacyLogLineMessage
	| { type: "started"; streamId: string; label: string }
	| {
			type: "status";
			streamId: string;
			status: StreamStatus;
			message: string;
	  }
	| {
			type: "resourceChanged";
			streamId: string;
			target: WatchResourceTarget;
			action: string;
	  }
	| {
			type: "resourceEventsChanged";
			streamId: string;
			target: WatchResourceTarget;
			action: string;
	  }
	| { type: "logLines"; streamId: string; lines: string[]; source?: LogLineSource }
	| { type: "error"; streamId: string; message: string }
	| { type: "stopped"; streamId: string };

export interface AppError {
	message: string;
	kind: string;
	credential?: CredentialFailure;
}

export const SUPPORTED_KINDS = [
	"Pod",
	"Deployment",
	"ReplicaSet",
	"StatefulSet",
	"DaemonSet",
	"Service",
	"Ingress",
	"ConfigMap",
	"Secret",
	"PersistentVolumeClaim",
	"Job",
	"CronJob",
] as const;

// Cluster-scoped kinds - have no namespace
export const CLUSTER_SCOPED_KINDS = [
	"Node",
	"StorageClass",
	"PersistentVolume",
	"CustomResourceDefinition",
] as const;

export type SupportedKind = (typeof SUPPORTED_KINDS)[number];
type ClusterScopedKind = (typeof CLUSTER_SCOPED_KINDS)[number];
export type AnyKind = SupportedKind | ClusterScopedKind;
export type ResourceKindSelection = AnyKind | DiscoveredResourceKind;

export type * from "./gitops-types";
export type * from "./health-types";
export type * from "./helm-types";

export type * from "./rbac-types";
export type * from "./yaml-types";
