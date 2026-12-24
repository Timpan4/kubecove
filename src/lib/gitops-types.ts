import type { JsonObject, JsonValue } from "./types";

/** The server leaves out a field the source does not set. An older one sends `null`. */
export interface ArgoApplicationSourceSummary {
	repoUrl?: string | null;
	targetRevision?: string | null;
	resolvedRevision?: string | null;
	path?: string | null;
	chart?: string | null;
	sourceMode?: "git" | "helm" | "plugin" | "unknown" | string | null;
	reference?: string | null;
}

export interface ArgoApplicationSummary {
	operationPhase?: string | null;
	refreshRequested?: string | null;
	name: string;
	cluster: string;
	namespace: string | null;
	project: string | null;
	syncStatus: string | null;
	healthStatus: string | null;
	healthAssessment?: import("./health-types").HealthAssessment;
	destinationNamespace: string | null;
	destinationServer: string | null;
	sourceRepo: string | null;
	sourceRevision: string | null;
	sourceMode?: "git" | "helm" | "multi" | "plugin" | "unknown";
	sourceCount?: number;
	sources?: ArgoApplicationSourceSummary[];
	resourceNamespaces: string[];
	trackedResourceCount?: number;
	age: string;
	createdAt?: string;
	resourceVersion?: string | null;
	uid?: string | null;
	/** Absent from an older server. */
	delivery?: import("./delivery-list-types").DeliveryListFacts;
}

export interface ArgoApplicationDetails {
	summary: ArgoApplicationSummary;
	yaml: string;
	metadata: JsonObject;
	status?: JsonObject;
}

export type ArgoServerEndpoint =
	| { kind: "externalHttps"; url: string }
	| {
			kind: "serviceTunnel";
			namespace: string;
			serviceName: string;
			servicePort: number;
			scheme: "https" | "http";
			rootPath?: string;
			tlsServerName?: string;
		};

export interface ArgoConnectionProfile {
	id: string;
	endpoint: ArgoServerEndpoint;
	url: string;
	clusterContext?: string | null;
	workspaceId?: string | null;
	kubeconfigSourceKey?: string | null;
	transport: "connected" | string;
	rememberCredential: boolean;
}

export interface ArgoConnectionStatus {
	profile: ArgoConnectionProfile | null;
	connected: boolean;
	username: string | null;
	unavailableReason: string | null;
}

export type ArgoServiceTunnelUnavailableReason =
	| "externalName"
	| "selectorRequired"
	| "noTcpPorts"
	| "noReadyPod"
	| "targetUnavailable";

export interface ArgoServerCapability {
	id: string;
	name: string;
	namespace: string | null;
	url: string | null;
	transport: "serviceTunnel" | string;
	endpoint: ArgoServerEndpoint | null;
	unavailableReason: string | null;
	unavailable?: ArgoServiceTunnelUnavailableReason | null;
	targetPod?: string | null;
	argoLabeled: boolean;
}

/**
 * A null Pod is a Service-level reconnect, which the backend accepts only with a remembered
 * credential saved after a full confirmation. HTTPS tunnels pin `certificateSha256`.
 */
export interface ArgoConfirmedTarget {
	namespace: string;
	serviceName: string;
	podName: string | null;
	certificateSha256?: string | null;
}

export interface ArgoTunnelTargetPreview {
	namespace: string;
	serviceName: string;
	podName: string;
	/** SHA-256 of the HTTPS certificate as lowercase hex; null for HTTP endpoints. */
	certificateSha256: string | null;
}

export interface ArgoApplicationRef {
	name: string;
	namespace?: string | null;
	project?: string | null;
	resourceVersion?: string | null;
	uid?: string | null;
	apiVersion?: string | null;
	context?: string | null;
	workspaceId?: string | null;
}

export interface ArgoApplicationHistory {
	id?: number | null;
	revision?: string | null;
	revisions: string[];
	deployedAt?: string | null;
	initiatedBy?: string | null;
	source?: JsonValue;
	sources: JsonValue[];
}

export interface ArgoManagedResource {
	group?: string | null;
	version?: string | null;
	kind?: string | null;
	namespace?: string | null;
	name?: string | null;
	status?: string | null;
	health?: string | null;
	hook?: boolean | null;
	requiresPruning?: boolean | null;
	targetState?: JsonValue;
	liveState?: JsonValue;
}

export interface ArgoResourceComparison {
	resource: ArgoManagedResource;
	targetState?: JsonValue;
	liveState?: JsonValue;
	normalizedLiveState?: JsonValue;
	predictedLiveState?: JsonValue;
	modified?: boolean | null;
	exact?: boolean | null;
	provenance?: string | null;
	availableActions: ArgoResourceAction[];
}

/** As Argo CD's resource actions endpoint reports it. */
export interface ArgoResourceActionParameter {
	name: string;
	type?: string;
	default?: string;
	/** Only an explicit `false` lets a parameter without a default be left out. */
	required?: boolean;
}

export interface ArgoResourceAction {
	name: string;
	displayName?: string;
	disabled?: boolean;
	params?: ArgoResourceActionParameter[];
}

export interface ArgoInspectionFailure {
	kind: string;
	message: string;
}

export interface ArgoConnectedFallback {
	transport: "connected";
	failure: ArgoInspectionFailure;
}

export interface ArgoApplicationInspector {
	operationRequested?: boolean;
	refreshRequested?: string | null;
	application: ArgoApplicationRef;
	status: JsonValue;
	history: ArgoApplicationHistory[];
	resources: ArgoManagedResource[];
	comparisons: ArgoResourceComparison[];
	conditions: JsonValue[];
	operationState: JsonValue;
	connected: boolean;
	transport: "connected" | "kubernetes";
	provenance: string;
	connectedFallback?: ArgoConnectedFallback;
}

export type ArgoOperationAction =
	| "refresh"
	| "hardRefresh"
	| "sync"
	| "retry"
	| "rollback"
	| "terminate"
	| "resourceAction";

export interface ArgoOperationRequest {
	connectionId?: string | null;
	transport: "connected" | "kubernetes";
	application: ArgoApplicationRef;
	action: ArgoOperationAction;
	revision?: string | null;
	resources: ArgoManagedResource[];
	prune?: boolean | null;
	dryRun?: boolean | null;
	/** Adds `Replace=true` to the sync options. It never forces. */
	replace?: boolean | null;
	historyId?: number | null;
	resourceAction?: string | null;
	resourceActionParameters?: unknown;
	resourceVersion?: string | null;
	clusterContext?: string | null;
	kubeconfigEnvVar?: string | null;
	syncPayload?: unknown;
	/** The operation a terminate or retry review is about. Rust sets it and ignores a client's value. */
	expectedOperationStartedAt?: string;
}

/** The settings Argo CD recorded for its last sync, which a retry submits again. */
export interface ArgoRecordedSync {
	startedAt: string;
	phase: string;
	message?: string;
	initiatedBy?: string;
	/** Absent when the sync used the Application's target revision. */
	revision?: string;
	revisions: string[];
	prune: boolean;
	dryRun: boolean;
	force: boolean;
	/** Argo CD ran no sync hooks, so a retry runs none either. */
	skipsHooks?: boolean;
	syncOptions: string[];
	/** Empty when the sync covered the whole Application. */
	resources: ArgoRecordedSyncResource[];
}

export interface ArgoRecordedSyncResource {
	group?: string;
	kind?: string;
	namespace?: string;
	name?: string;
}

/** The operation Argo CD is running now, which a terminate review targets. */
export interface ArgoActiveOperation {
	startedAt: string;
	phase: string;
	revision?: string;
	initiatedBy?: string;
}

export interface ArgoOperationPreflight {
	allowed: boolean;
	transport: string;
	action: string;
	reason?: string | null;
	sessionId?: string | null;
	expiresAt?: number | null;
	reviewedRequest?: ArgoOperationRequest | null;
	recordedSync?: ArgoRecordedSync;
	activeOperation?: ArgoActiveOperation;
	/** Every sync option a reviewed sync or retry runs with, the Application's own included. */
	syncOptions?: string[];
}

export interface ArgoOperationConfirmation {
	sessionId: string;
	confirmation: string;
}

export interface ArgoOperationResult {
	accepted: boolean;
	transport: string;
	message: string;
	operation?: unknown;
}

export interface ArgoApplicationSetSummary {
	name: string;
	cluster: string;
	namespace: string | null;
	age: string;
	createdAt?: string;
	project: string | null;
	status: string | null;
	syncStatus: string | null;
	healthStatus: string | null;
	healthAssessment?: import("./health-types").HealthAssessment;
	destinationNamespace: string | null;
	destinationServer: string | null;
	sourceRepo: string | null;
	sourceRevision: string | null;
}

export interface ArgoApplicationSetDetails {
	summary: ArgoApplicationSetSummary;
	yaml: string;
	metadata: JsonObject;
}

export interface ArgoAppProjectSummary {
	name: string;
	cluster: string;
	namespace: string | null;
	age: string;
	createdAt?: string;
	description: string | null;
	status: string | null;
	healthAssessment?: import("./health-types").HealthAssessment;
}

export interface ArgoAppProjectDetails {
	summary: ArgoAppProjectSummary;
	yaml: string;
	metadata: JsonObject;
}

export interface FluxResourceKind {
	group: string;
	version: string;
	apiVersion: string;
	kind: string;
	plural: string;
	namespaced: boolean;
	category: string;
}

export interface FluxDetectionSummary {
	detected: boolean;
	kinds: FluxResourceKind[];
	missingKinds: FluxResourceKind[];
}

export interface FluxInventoryResource {
	id: string;
	version?: string;
}

export interface FluxResourceSummary {
	cluster: string;
	name: string;
	namespace: string | null;
	age: string;
	createdAt?: string;
	resourceKind: FluxResourceKind;
	healthAssessment: import("./health-types").HealthAssessment;
	readyStatus?: string;
	suspended?: boolean;
	sourceKind?: string;
	sourceName?: string;
	sourceNamespace?: string;
	interval?: string;
	lastAppliedRevision?: string;
	lastAttemptedRevision?: string;
	artifactRevision?: string;
	readyReason?: string;
	message?: string;
	inventory: FluxInventoryResource[];
	inventoryPartial?: boolean;
	uid?: string;
	/** Absent from an older server. */
	delivery?: import("./delivery-list-types").DeliveryListFacts;
}

export interface FluxResourceDetails {
	summary: FluxResourceSummary;
	yaml: string;
	metadata: JsonObject;
	status?: JsonObject;
}
