import type { DeliveryGap, DeliveryObjectRef } from "./delivery-types";
import type { RbacAccessReviewResult, RbacAccessReviewTarget, RbacSubjectSummary } from "./rbac-types";
import type { AutoscalerStatus, CreationRefusal, NodeAmount, PodScheduling, ReportedCondition, ReportedEvent } from "./workload-diagnosis-types";

/** Mirrors `rust/crates/models/src/access_capacity.rs`, which documents where each field is read from. */
export interface AccessExplanationRequest {
	clusterContext: string;
	/** The denied operation. The identity is always the one the context signs in as. */
	target: RbacAccessReviewTarget;
	kubeconfigEnvVar?: string;
}

export interface AccessExplanation {
	cluster: string;
	readAt: string;
	target: RbacAccessReviewTarget;
	/** Absent when the API server did not say who it sees. */
	identity?: AccessIdentity;
	/** The fresh decision. Absent when it could not be made, which is not a denial. */
	decision?: RbacAccessReviewResult;
	summary: string;
	/** Bindings that name the identity, matches first, then the nearest misses. */
	bindings: AccessBinding[];
	omittedBindings: number;
	/** Roles whose rule matches, with no observed binding to the identity that applies here. */
	unboundRoles: AccessRole[];
	omittedRoles: number;
	gaps: DeliveryGap[];
}

export interface AccessIdentity {
	username: string;
	groups: string[];
}

export type AccessEvidence = "matches" | "nearly" | "roleUnreadable" | "roleMissing";

export interface AccessBinding {
	binding: DeliveryObjectRef;
	subjects: RbacSubjectSummary[];
	role: DeliveryObjectRef;
	evidence: AccessEvidence;
	rule?: AccessRule;
	differences: AccessDifference[];
}

export interface AccessRole {
	role: DeliveryObjectRef;
	rule: AccessRule;
	/** Why a binding to the identity could exist unseen. Only an empty list says that there is none. */
	bindingGaps: DeliveryGap[];
}

export interface AccessRule {
	verbs: string[];
	apiGroups: string[];
	resources: string[];
	resourceNames: string[];
	nonResourceUrls: string[];
}

export type AccessField = "verb" | "apiGroup" | "resource" | "resourceName" | "namespace" | "nonResourceUrl";

export interface AccessDifference {
	field: AccessField;
	/** Empty for the core API group, and for no name or namespace. */
	wanted: string;
	allowed: string[];
}

export interface CapacityChainRequest {
	clusterContext: string;
	kind: string;
	name: string;
	namespace: string;
	uid?: string;
	kubeconfigEnvVar?: string;
}

export interface CapacityChain {
	cluster: string;
	readAt: string;
	object: DeliveryObjectRef;
	/** Controllers above the object, nearest first. The last one is the workload. */
	owners: DeliveryObjectRef[];
	findings: CapacityFinding[];
	pods?: CapacityPods;
	/** The Pod that waits for a node. */
	pending?: PendingPod;
	creation?: CreationRefusal;
	/** What one Pod requests. Not measured use. */
	requests: PodScheduling["requests"];
	constraints: PodScheduling["constraints"];
	/** Absent when no running Pod has a sample. */
	measured?: MeasuredUse;
	/** Absent when they were not read, as are `quotas`, `limitRanges` and `nodes`. */
	autoscalers?: AutoscalerStatus[];
	quotas?: CapacityQuota[];
	limitRanges?: CapacityLimitRange[];
	nodes?: CapacityNodes;
	/** KEDA and Karpenter, in that order. */
	providers: CapacityProvider[];
	gaps: DeliveryGap[];
}

export type CapacityFindingKind = "quotaExhausted" | "missingMetric" | "unsatisfiedConstraint" | "insufficientRoom" | "atMaximum";

export interface CapacityFinding {
	kind: CapacityFindingKind;
	summary: string;
	object?: DeliveryObjectRef;
}

export interface CapacityPods {
	desired?: number;
	running: number;
	/** Pending Pods without a node. */
	waiting: number;
}

export interface PendingPod {
	object: DeliveryObjectRef;
	condition?: ReportedCondition;
	events: ReportedEvent[];
	reasons?: PodScheduling["reasons"];
}

export interface MeasuredUse {
	/** Running Pods with a sample. The amounts add up only these. */
	pods: number;
	sampledAt?: string;
	amounts: { resource: string; used: string; requested?: string }[];
}

export interface CapacityQuota {
	object: DeliveryObjectRef;
	/** Scopes that limit which Pods the quota counts. */
	scopes: string[];
	limits: CapacityQuotaLimit[];
}

export interface CapacityQuotaLimit {
	resource: string;
	used?: string;
	hard: string;
	/** What one more Pod of the workload counts. */
	perPod?: string;
	/** One more Pod does not fit. */
	short: boolean;
}

export interface CapacityLimitRange {
	object: DeliveryObjectRef;
	limits: LimitRangeAmount[];
}

export interface LimitRangeAmount {
	appliesTo: string;
	resource: string;
	min?: string;
	max?: string;
	defaultRequest?: string;
	defaultLimit?: string;
}

export interface CapacityNodes {
	read: number;
	/** Absent when the Pods of every namespace were not readable. */
	podsRead?: number;
	nodes: CapacityNode[];
	/** Declared constraints that are not compared with nodes. */
	notCompared: string[];
}

export interface CapacityNode {
	name: string;
	amounts: NodeAmount[];
	/** Known constraints the Pod does not meet here. An empty list does not promise a place. */
	obstacles: { kind: NodeObstacleKind; detail: string }[];
}

export type NodeObstacleKind = "cordoned" | "taint" | "nodeSelector" | "nodeAffinity";

export interface CapacityProvider {
	provider: "keda" | "karpenter";
	state: "notInstalled" | "read" | "unreadable";
	objects: CapacityProviderObject[];
}

export interface CapacityProviderObject {
	object: DeliveryObjectRef;
	relation: string;
	facts: { label: string; value: string }[];
	/** Conditions that are not in their good state. */
	conditions: ReportedCondition[];
}
