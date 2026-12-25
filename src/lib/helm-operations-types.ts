import type { PlanItem, PlanItemOutcome, PlanItemOutcomeState, PlanObjectRef, PlanRunState } from "./plans-types";

/** Reviewed Helm release operations and chart sources (ADR 0050). Rust renders, reviews and writes. */

export type HelmOperationKind = "install" | "upgrade" | "rollback" | "uninstall";
export type HelmStorageKind = "Secret" | "ConfigMap";

export interface HelmOperationTarget {
	clusterContext: string;
	namespace: string;
	name: string;
}

export interface HelmOperationStateRequest {
	target: HelmOperationTarget;
	/** A new release always uses a Secret. */
	storageKind?: HelmStorageKind;
	kubeconfigEnvVar?: string;
}

/** The status in the latest release record. It says nothing about the health of the workloads. */
export type HelmReleaseCondition =
	| "notInstalled"
	| "deployed"
	| "failed"
	| "pendingInstall"
	| "pendingUpgrade"
	| "pendingRollback"
	| "uninstalling"
	| "uninstalled"
	| "superseded"
	| "unknown";

export interface HelmChartIdentity {
	name: string;
	version: string;
	appVersion?: string;
}

export interface HelmReleaseRevision {
	revision: number;
	status: HelmReleaseCondition;
	chart?: HelmChartIdentity;
	updatedAt?: string;
	description?: string;
	rollbackBlockedReason?: string;
}

/** A GitOps object that manages the release or its objects. It can overwrite a direct change. */
export interface HelmReleaseOwner {
	controller: "argoCd" | "flux";
	object: PlanObjectRef;
	message: string;
	/** Where a lasting change belongs. */
	durableSource: string;
}

export interface HelmOperationAvailability {
	operation: HelmOperationKind;
	available: boolean;
	blockedReason?: string;
}

/** Only an uninstall works without the engine. */
export interface HelmEngineStatus {
	available: boolean;
	helmVersion?: string;
	reason?: string;
}

/** One value the user supplied for the current revision. `value` is absent when redacted. */
export interface HelmValue {
	path: string;
	value?: string;
	redacted: boolean;
}

export interface HelmOperationState {
	target: HelmOperationTarget;
	storageKind: HelmStorageKind;
	status: HelmReleaseCondition;
	statusMessage?: string;
	currentRevision?: number;
	/** Newest first. */
	revisions: HelmReleaseRevision[];
	values: HelmValue[];
	owners: HelmReleaseOwner[];
	/** Owner evidence that could not be read. Empty `owners` is then not proof. */
	ownersGap?: string;
	operations: HelmOperationAvailability[];
	engine: HelmEngineStatus;
}

/** `merge` keeps the current user-supplied values below the document. `replace` drops them. */
export type HelmValuesMode = "merge" | "replace";

export type HelmOperationIntent =
	| { operation: "install"; chartDigest: string; valuesYaml: string; createNamespace: boolean }
	| { operation: "upgrade"; chartDigest: string; valuesYaml: string; valuesMode: HelmValuesMode; expectedRevision: number }
	| { operation: "rollback"; toRevision: number; expectedRevision: number }
	| { operation: "uninstall"; expectedRevision: number; keepHistory: boolean };

export interface HelmOperationRequest {
	target: HelmOperationTarget;
	storageKind?: HelmStorageKind;
	intent: HelmOperationIntent;
	skipHooks?: boolean;
	kubeconfigEnvVar?: string;
}

export interface HelmValueChange {
	path: string;
	change: "added" | "changed" | "removed";
	before?: string;
	after?: string;
	/** Both sides are withheld. */
	redacted: boolean;
}

export type HelmHookEvent =
	| "preInstall"
	| "postInstall"
	| "preUpgrade"
	| "postUpgrade"
	| "preRollback"
	| "postRollback"
	| "preDelete"
	| "postDelete";

/** A hook that this operation runs. What its containers do is unknown before they run. */
export interface HelmHookEffect {
	id: string;
	event: HelmHookEvent;
	target: PlanObjectRef;
	weight: number;
	cleanup: string;
	effect: string;
	manifestYaml: string;
	blockedReason?: string;
}

/** `kept`: it exists and Helm leaves it. `differs`: the chart has another version. `missing`: this operation does not create it. */
export type HelmCrdState = "create" | "kept" | "differs" | "missing" | "unavailable";

export interface HelmCrdEffect {
	id: string;
	name: string;
	state: HelmCrdState;
	effect: string;
}

/** An object that a template read while it rendered. No `name` means a list. */
export interface HelmTemplateLookup {
	apiVersion: string;
	kind: string;
	namespace?: string;
	name?: string;
	found: boolean;
}

export type HelmSchemaState = "passed" | "failed" | "absent" | "notApplicable";

export interface HelmOperationPreview {
	/** Absent when nothing can be confirmed. `blockedReason` then says why. */
	reviewId?: string;
	blockedReason?: string;
	target: HelmOperationTarget;
	operation: HelmOperationKind;
	effect: string;
	fromRevision?: number;
	newRevision?: number;
	chartBefore?: HelmChartIdentity;
	chartAfter?: HelmChartIdentity;
	chartDigest?: string;
	/** Keyed to the session, so compare it only inside one session. */
	valuesDigest?: string;
	owners: HelmReleaseOwner[];
	ownersGap?: string;
	values: HelmValueChange[];
	schema: HelmSchemaState;
	schemaMessage?: string;
	missingDependencies: HelmChartDependency[];
	/** The objects of the release manifest, in execution order. Hooks and CRDs are not in here. */
	items: PlanItem[];
	/** In the order they run. */
	hooks: HelmHookEffect[];
	crds: HelmCrdEffect[];
	lookups: HelmTemplateLookup[];
	notices: string[];
}

export interface HelmOperationConfirmation {
	reviewId: string;
}

export interface HelmOperationRunRequest {
	runId: string;
}

export interface HelmHookOutcome {
	id: string;
	event: HelmHookEvent;
	target: PlanObjectRef;
	/** `applied` means that a Job or Pod completed, and that another kind was created. */
	state: PlanItemOutcomeState;
	message?: string;
}

export interface HelmCrdOutcome {
	id: string;
	name: string;
	state: PlanItemOutcomeState;
	message?: string;
}

/** The write of the release record, which is separate from the objects. */
export interface HelmRecordOutcome {
	revision?: number;
	status: HelmReleaseCondition;
	state: PlanItemOutcomeState;
	message?: string;
}

/** The backend session owns the run. Read it again after a reconnect and never start it again. */
export interface HelmOperationRun {
	runId: string;
	target: HelmOperationTarget;
	operation: HelmOperationKind;
	state: PlanRunState;
	message: string;
	record: HelmRecordOutcome;
	items: PlanItemOutcome[];
	hooks: HelmHookOutcome[];
	crds: HelmCrdOutcome[];
	startedAt: string;
	finishedAt?: string;
}

/** `repository` is an `index.yaml` below an `https://` address, `registry` an `oci://` address. */
export type HelmChartSourceKind = "repository" | "registry";

/** A source the user approved in this session. Nothing is fetched until the user asks for it. */
export interface HelmChartSource {
	id: string;
	name: string;
	kind: HelmChartSourceKind;
	url: string;
	hasCredentials: boolean;
}

/** Rust keeps the credentials in memory for the session and never returns them. */
export interface HelmChartSourceApproval {
	name: string;
	url: string;
	username?: string;
	password?: string;
}

export interface HelmChartSourceRequest {
	sourceId: string;
}

export interface HelmChartSearchRequest {
	sourceId: string;
	query?: string;
}

export interface HelmChartSummary {
	name: string;
	latestVersion: string;
	appVersion?: string;
	description?: string;
	deprecated: boolean;
}

export interface HelmChartSearchResult {
	charts: HelmChartSummary[];
	total: number;
}

export interface HelmChartVersionsRequest {
	sourceId: string;
	chart: string;
}

export interface HelmChartVersion {
	version: string;
	appVersion?: string;
	createdAt?: string;
	deprecated: boolean;
}

export interface HelmChartFetchRequest {
	sourceId: string;
	chart: string;
	version: string;
}

/** A packaged chart (`.tgz`) the user picked, in base64. */
export interface HelmChartFile {
	fileName: string;
	content: string;
}

export interface HelmChartDependency {
	name: string;
	version?: string;
	repository?: string;
	missing: boolean;
}

/** A chart the session holds. The digest pins it for the review and the execution. */
export interface HelmChartDetails {
	digest: string;
	origin: string;
	/** The source published a digest and it matched. */
	digestVerified: boolean;
	chart: HelmChartIdentity;
	description?: string;
	kubeVersion?: string;
	deprecated: boolean;
	defaultValuesYaml: string;
	hasSchema: boolean;
	dependencies: HelmChartDependency[];
	crds: string[];
	usesLookup: boolean;
}
