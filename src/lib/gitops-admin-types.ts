import type { DeliveryObjectRef } from "./delivery-types";
import type { GitOpsControllerProvider, GitOpsProviderState, GitOpsReadGap } from "./gitops-controllers";

/**
 * Mirrors `rust/crates/models/src/gitops_admin.rs` (ADR 0054). Shared failures are open to everyone
 * and name only readable objects. The inventories are empty without the permission in `access`.
 */

/** A `controller` cause means its objects wait, not that they failed. */
export type GitOpsCauseKind = "controller" | "destination" | "repository" | "source";

export interface GitOpsFailureCause {
	provider: GitOpsControllerProvider;
	kind: GitOpsCauseKind;
	/** The address without credentials, the destination, or `Kind namespace/name`. */
	label: string;
	/** Set only when the user may read it. */
	object?: DeliveryObjectRef;
}

export interface GitOpsAffectedConsumer {
	object: DeliveryObjectRef;
	/** The Argo CD project. */
	project?: string;
	/** `waiting` does not report this failure, but gets nothing new until the cause is gone. */
	state: "failing" | "waiting";
	message?: string;
	since?: string;
	/** The object it waits for, when the failure reaches it through a dependency. */
	via?: DeliveryObjectRef;
}

/** Objects the user may not read. Never names one. */
export interface GitOpsHiddenObjects {
	/** Absent when Kubernetes gives no number. */
	count?: number;
	message: string;
}

export interface GitOpsFailureGroup {
	/** Stable for one cause between reads. */
	id: string;
	cause: GitOpsFailureCause;
	message: string;
	since?: string;
	affected: GitOpsAffectedConsumer[];
	hidden?: GitOpsHiddenObjects;
}

/** Stays listed while a controller group also holds the object. */
export interface GitOpsIndependentFailure {
	provider: GitOpsControllerProvider;
	object: DeliveryObjectRef;
	project?: string;
	message: string;
	since?: string;
}

export interface GitOpsSharedFailures {
	cluster: string;
	readAt: string;
	groups: GitOpsFailureGroup[];
	independent: GitOpsIndependentFailure[];
	/** False when a consumer may be missing. */
	complete: boolean;
	readGaps: GitOpsReadGap[];
}

/** Reading Applications, Kustomizations or HelmReleases never grants it. */
export interface GitOpsAdminAccess {
	allowed: boolean;
	requiredPermission: string;
	reason?: string;
}

/** What the objects that use it report. KubeCove does not connect to it. */
export interface GitOpsConnectionHealth {
	state: "working" | "failing" | "notReported";
	detail: string;
}

export interface GitOpsDependents {
	objects: DeliveryObjectRef[];
	/** Set when more may exist. */
	hidden?: GitOpsHiddenObjects;
}

export type ArgoRepositoryType = "git" | "helm" | "oci";

export interface ArgoAdminRepository {
	/** The Secret that registers it. Absent for `unregistered`. */
	object?: DeliveryObjectRef;
	role: "repository" | "credentialTemplate" | "unregistered";
	name?: string;
	url: string;
	repositoryType: ArgoRepositoryType;
	managedBy?: DeliveryObjectRef;
	connection: GitOpsConnectionHealth;
	dependents: GitOpsDependents;
}

export interface ArgoAdminDestination {
	/** Absent for the cluster Argo CD runs in, and for one that is not registered. */
	object?: DeliveryObjectRef;
	name: string;
	server?: string;
	registered: boolean;
	managedBy?: DeliveryObjectRef;
	connection: GitOpsConnectionHealth;
	dependents: GitOpsDependents;
}

export interface ArgoProjectRole {
	name: string;
	description?: string;
	policies: string[];
	groups: string[];
	tokens: number;
}

export interface ArgoProjectDestination {
	server?: string;
	name?: string;
	namespace: string;
}

export interface ArgoAdminProject {
	object: DeliveryObjectRef;
	/** An edit sends it back, so that it only replaces what the user saw. */
	resourceVersion: string;
	description?: string;
	/** Without users, passwords and queries. */
	sourceRepos: string[];
	destinations: ArgoProjectDestination[];
	roles: ArgoProjectRole[];
	/** `reporting` counts the readable Applications that report orphaned resources. */
	orphans: { enabled: boolean; warns: boolean; ignored: number; reporting: number };
	dependents: GitOpsDependents;
}

/** Never show `unreadable` as not configured. */
export type GitOpsConfigurationState = "configured" | "notConfigured" | "unreadable";

export interface ArgoSignIn {
	state: GitOpsConfigurationState;
	/** `OIDC`, or `Dex: github` for each connector type. */
	types: string[];
	adminEnabled?: boolean;
	defaultRole?: string;
}

export interface ArgoNotifications {
	state: GitOpsConfigurationState;
	services: string[];
	triggers: string[];
	templates: number;
}

export interface ArgoAdminInstance {
	namespace: string;
	instance?: string;
	version?: string;
	access: GitOpsAdminAccess;
	repositories: ArgoAdminRepository[];
	destinations: ArgoAdminDestination[];
	projects: ArgoAdminProject[];
	signIn?: ArgoSignIn;
	notifications?: ArgoNotifications;
}

export interface ArgoAdminInventory {
	cluster: string;
	readAt: string;
	/** `notInstalled` is the only claim of absence. */
	state: GitOpsProviderState;
	instances: ArgoAdminInstance[];
	readGaps: GitOpsReadGap[];
}

/** An absent flag means that the workload could not be read. */
export interface FluxAdminController {
	component: string;
	namespace: string;
	version?: string;
	crossNamespaceRefsBlocked?: boolean;
	defaultServiceAccount?: string;
}

export interface FluxReconciliationLatency {
	object: DeliveryObjectRef;
	interval?: string;
	lastReconciledAt?: string;
	/** Flux before 2.7 does not report it. */
	duration?: string;
	/** No reconciliation finished within twice the interval. */
	overdue: boolean;
}

export interface FluxSourceFailure {
	object: DeliveryObjectRef;
	message: string;
	since?: string;
	dependents: GitOpsDependents;
}

/** Whose permissions the objects apply with. Never a claim of isolation: account permissions are not checked. */
export type FluxTenantIdentity = "ownAccounts" | "controller" | "notKnown";

export interface FluxTenantBoundary {
	namespace: string;
	objects: number;
	identity: FluxTenantIdentity;
	detail: string;
}

export interface FluxCrossNamespaceReference {
	object: DeliveryObjectRef;
	target: DeliveryObjectRef;
	field: string;
	/** Absent when the controller's flag could not be read. */
	blocked?: boolean;
}

export interface FluxImpersonation {
	namespace: string;
	serviceAccount: string;
	/** Absent when it could not be checked. */
	exists?: boolean;
	/** From the controller's default, not from the object's spec. */
	defaulted: boolean;
	objects: DeliveryObjectRef[];
}

export interface FluxInstanceSummary {
	object: DeliveryObjectRef;
	requestedVersion?: string;
	appliedRevision?: string;
	components: string[];
	sync?: string;
	ready?: boolean;
	message?: string;
}

export interface FluxResourceSetSummary {
	object: DeliveryObjectRef;
	inputProviders: DeliveryObjectRef[];
	inlineInputs: number;
	generated: DeliveryObjectRef[];
	ready?: boolean;
	message?: string;
}

export interface FluxOperatorInventory {
	instances: FluxInstanceSummary[];
	resourceSets: FluxResourceSetSummary[];
}

export interface FluxAdminInventory {
	cluster: string;
	readAt: string;
	state: GitOpsProviderState;
	access: GitOpsAdminAccess;
	controllers: FluxAdminController[];
	missingKinds: string[];
	unknownKinds: string[];
	latency: FluxReconciliationLatency[];
	sourceFailures: FluxSourceFailure[];
	tenants: FluxTenantBoundary[];
	crossNamespace: FluxCrossNamespaceReference[];
	impersonation: FluxImpersonation[];
	/** Absent when the cluster does not serve the Flux Operator kinds. */
	operator?: FluxOperatorInventory;
	readGaps: GitOpsReadGap[];
}

/** Names a Secret in the Argo CD namespace. A client never sends or receives a credential. */
export interface GitOpsCredentialReference {
	source: "secret";
	name: string;
	uid: string;
}

export interface GitOpsAdminTarget {
	name: string;
	uid: string;
}

/** Roles, windows and signature keys keep their live values. */
export interface ArgoProjectSettings {
	description?: string;
	/** An entry that reads as the inventory showed it keeps its live value, with what the inventory hides. */
	sourceRepos: string[];
	destinations: ArgoProjectDestination[];
	/** Absent turns orphan monitoring off. `true` also adds warnings. */
	orphanWarnings?: boolean;
}

export type GitOpsAdminChange =
	| { action: "registerRepository"; name: string; url: string; repositoryType: ArgoRepositoryType; credential?: GitOpsCredentialReference }
	| { action: "registerDestination"; name: string; server: string; credential: GitOpsCredentialReference }
	| { action: "createProject"; name: string; settings: ArgoProjectSettings }
	| { action: "editProject"; target: GitOpsAdminTarget; resourceVersion: string; settings: ArgoProjectSettings }
	| { action: "rotateRepositoryCredential" | "rotateDestinationCredential"; target: GitOpsAdminTarget; credential: GitOpsCredentialReference }
	| { action: "removeRepository" | "removeDestination" | "removeProject"; target: GitOpsAdminTarget };

export interface GitOpsAdminRequest {
	clusterContext: string;
	/** The namespace of the Argo CD instance. */
	namespace: string;
	change: GitOpsAdminChange;
	kubeconfigEnvVar?: string;
}

export type FluxExportPurpose = "bootstrap" | "upgrade" | "recovery";

export interface FluxAdminExportRequest {
	clusterContext: string;
	purpose: FluxExportPurpose;
	/** Required for an upgrade. */
	version?: string;
	kubeconfigEnvVar?: string;
}

/** A change for the owning repository. KubeCove never applies or pushes it. */
export interface FluxAdminExport {
	purpose: FluxExportPurpose;
	repository?: string;
	files: { path: string; content: string }[];
	steps: string[];
	notices: string[];
}
