/** Mirrors `rust/crates/models/src/delivery.rs`, the evidence contract of a delivery trace. */

/** How a fact is known. */
export type DeliveryBasis =
	/** Written by Argo CD or Flux in its own object. True as of that controller's last report. */
	| "controllerReport"
	/** Read from the live object itself in this trace, matched by UID where one is known. */
	| "liveObservation"
	/** Configured by a person or a tool in a spec, label or annotation. */
	| "declared"
	/** Derived by KubeCove from other facts, such as a sync window schedule. */
	| "inferred";

/**
 * An exact object in one context. `uid` is set only when it was read from the live object or an
 * owner reference; a reference without one is by name and unverified.
 */
export interface DeliveryObjectRef {
	cluster: string;
	apiVersion?: string;
	kind: string;
	namespace?: string;
	name: string;
	uid?: string;
}

export interface DeliveryEvidence {
	basis: DeliveryBasis;
	object: DeliveryObjectRef;
	/** The field the fact was read from, such as `status.lastAppliedRevision`. */
	field: string;
	/** When the source recorded the fact, if it says so. Not the time KubeCove read it. */
	recordedAt?: string;
}

export type DeliveryProvider = "argo" | "flux";

/**
 * What to trace. `uid` is the identity the user is looking at; a live object with another UID is
 * reported as replaced and never traced as if it were the same object.
 */
export interface DeliveryTraceTarget {
	role: DeliveryTargetRole;
	/** Required for a controller, which can share a kind name with another API group. */
	apiVersion?: string;
	kind: string;
	namespace?: string;
	name: string;
	uid?: string;
}

export type DeliveryTargetRole =
	/** A Pod, ReplicaSet, Deployment, StatefulSet or DaemonSet. */
	| "workload"
	/** An Argo CD Application, or a Flux Kustomization or HelmRelease. */
	| "controller";

export type DeliveryIdentity =
	/** The live object has the requested UID. */
	| "verified"
	/** The live object was read, but the request named no UID to compare. */
	| "nameOnly"
	/** A different object now has this name. */
	| "replaced"
	| "missing"
	/** The object could not be read. See the trace's gaps. */
	| "unreadable";

/** One controller's claim to manage an object, read from that object's metadata. */
export interface DeliveryClaim {
	provider: DeliveryProvider;
	kind: string;
	name: string;
	namespace?: string;
	/** The object that carries the claim, and the label or annotation it is in. */
	evidence: DeliveryEvidence;
	confirmation: DeliveryClaimConfirmation;
}

export type DeliveryClaimConfirmation =
	/** The controller's own report lists the object. */
	| "confirmed"
	/** The controller was read completely and does not list the object. */
	| "notReported"
	/** The controller could not be read, or its report is truncated. */
	| "unknown";

export type DeliveryRevisionRole =
	/** Configured target, such as a branch or chart range. */
	| "configured"
	/** Resolved and available to the controller: a Flux artifact, or Argo CD's compared revision. */
	| "available"
	/** Most recent attempt, whether or not it succeeded. */
	| "attempted"
	/** Last revision the controller reports it applied successfully. */
	| "applied";

export interface DeliveryRevision {
	role: DeliveryRevisionRole;
	value: string;
	/** Index into the controller's `sources`. Absent when the report is not known to be of them, such as one from before the spec named another repository. */
	sourceIndex?: number;
	evidence: DeliveryEvidence;
}

/** One input of a controller. */
export interface DeliverySource {
	/** Repository, bucket or chart, without credentials. */
	label: string;
	path?: string;
	/** The Flux source object. Argo CD sources are not Kubernetes objects. */
	object?: DeliveryObjectRef;
}

/** A controller status shown as reported, such as Argo CD health or a Flux Ready condition. */
export interface DeliveryStatusFact {
	label: string;
	value: string;
	message?: string;
	evidence: DeliveryEvidence;
}

export type DeliveryDestinationState =
	/** The controller applies to the cluster it was read from. */
	| "sameCluster"
	/** The controller applies elsewhere and no verified context maps to it. Live navigation stops. */
	| "unverified";

export interface DeliveryDestination {
	state: DeliveryDestinationState;
	/** The destination as the controller declares it. Never a credential. */
	label: string;
	namespace?: string;
	evidence: DeliveryEvidence;
}

export type DeliveryBlockerKind =
	| "syncWindow"
	/** Automated sync is off, so a person has to start it. */
	| "manualSync"
	| "suspended"
	| "dependency"
	| "source"
	/** The controller tried and failed. */
	| "reconcile"
	/** The change reached Kubernetes and the workload did not become ready. */
	| "rollout";

/** The reason a pending change is not delivered. `evidence` holds the facts that establish it. */
export interface DeliveryBlocker {
	kind: DeliveryBlockerKind;
	/** True for a hold someone configured, false for a failure. */
	intentional: boolean;
	message: string;
	evidence: DeliveryEvidence[];
	/** The next object to inspect. */
	inspect: DeliveryObjectRef;
	/** Earliest time the hold can end, when it can be computed. */
	nextEligibleAt?: string;
}

export type DeliveryGapReason =
	| "denied"
	| "missing"
	| "unavailable"
	| "truncated"
	/** The source exists but does not carry this fact. */
	| "notReported";

/** Evidence the trace needed and does not have. */
export interface DeliveryGap {
	reason: DeliveryGapReason;
	message: string;
	object?: DeliveryObjectRef;
}

export type DeliveryState =
	/** The controller reports the available revision applied and the traced workloads rolled out. */
	| "delivered"
	/** A newer revision is available and a configured hold stops it. */
	| "held"
	/** A newer revision is available and a dependency or source stops it. */
	| "blocked"
	/** The controller or the rollout failed. */
	| "failed"
	| "progressing"
	/** The evidence does not establish any other state. */
	| "unverified";

/** One controller's view of the delivery, from its own objects. */
export interface DeliveryController {
	provider: DeliveryProvider;
	object: DeliveryObjectRef;
	state: DeliveryState;
	statuses: DeliveryStatusFact[];
	destination: DeliveryDestination;
	sources: DeliverySource[];
	revisions: DeliveryRevision[];
	/** First blocker first: the one to resolve before the others matter. */
	blockers: DeliveryBlocker[];
	/**
	 * Claims on the controller object itself, such as an Argo CD Application that manages a Flux
	 * HelmRelease. This nesting is valid ownership, not a conflict.
	 */
	managedBy: DeliveryClaim[];
	/** Workloads the controller reports it manages, by name. */
	managedWorkloads: DeliveryObjectRef[];
	gaps: DeliveryGap[];
	/** Parents and source roles, for a provider that reports them. */
	lineage?: DeliveryLineage;
}

/** What produced a controller object, and how its sources feed each other. */
export interface DeliveryLineage {
	/** Nearest first. `child` links each parent to the controller or to another parent. */
	parents: DeliveryParent[];
	/** One entry per source of a controller that has several. */
	sourceRoles: DeliverySourceRole[];
}

export type DeliveryParentRelation =
	/** An ApplicationSet generated the child, which names it as its controller by UID. */
	| "generatedBy"
	/** An Application claims the child and reports it in its managed resources, by name. */
	| "managedBy";

export interface DeliveryParent {
	relation: DeliveryParentRelation;
	object: DeliveryObjectRef;
	child: DeliveryObjectRef;
	/** Confirmed when the live parent has the UID the child names, or reports the child. */
	confirmation: DeliveryClaimConfirmation;
	/** The child's reference to its parent first. */
	evidence: DeliveryEvidence[];
	overwrite: DeliveryOverwrite;
	/**
	 * Generators the ApplicationSet declares. Argo CD does not record which element of them
	 * produced a child.
	 */
	generators?: DeliveryGenerator[];
}

export type DeliveryOverwriteEffect =
	/** The parent resets the edit by itself. */
	| "resets"
	/** The edit lasts until the parent's next sync. */
	| "resetsOnSync"
	/** The parent is configured not to update an existing child. */
	| "keeps"
	/** The parent was not read, or is not confirmed to manage the child. */
	| "unknown";

/** What the parent's own configuration says about a direct edit to the child. */
export interface DeliveryOverwrite {
	effect: DeliveryOverwriteEffect;
	message: string;
	/** Fields of the child that the parent ignores or preserves, as the parent declares them. */
	exceptions?: string[];
	evidence: DeliveryEvidence[];
}

export interface DeliveryGenerator {
	/** The generator's key in the spec, such as `list`, `git` or `matrix`. */
	kind: string;
	/** Its field shows the nesting, such as `spec.generators[0].matrix.generators[1].git`. */
	evidence: DeliveryEvidence;
}

export interface DeliverySourceRole {
	/** Index into the controller's `sources`, as in `DeliveryRevision.sourceIndex`. */
	sourceIndex: number;
	/** False for a source that only holds files for the others. */
	renders: boolean;
	/** The name other sources use for this one, without the `$`. */
	reference?: string;
	/** Helm files this source reads from another one. */
	valuesFrom: DeliveryValuesFile[];
}

export interface DeliveryValuesFile {
	/** As declared, such as `$values/prod.yaml`. The rest is relative to that repository's root. */
	file: string;
	/** The source that holds the file. Absent when no single source has that reference name. */
	sourceIndex?: number;
	evidence: DeliveryEvidence;
}

export interface DeliveryContainer {
	name: string;
	/** True for an init container, whose status is in `status.initContainerStatuses`. */
	init?: boolean;
	/** Image in the Pod spec. The container can still run another one after an in-place edit. */
	image: string;
	/** Image the kubelet reports. Absent when it reports none. */
	reportedImage?: string;
	/** Image digest the kubelet reports it runs. */
	imageId?: string;
	ready: boolean;
	/** Waiting or terminated reason, such as `ImagePullBackOff`. */
	reason?: string;
}

export interface DeliveryPod {
	object: DeliveryObjectRef;
	ready: boolean;
	/** Whether it runs the workload's current template. Absent when that is unknown. */
	revision?: "current" | "previous";
	containers: DeliveryContainer[];
}

export type DeliveryRollout = "complete" | "progressing" | "failed" | "unknown";

/** Live observation of one workload and its Pods. Always LiveObservation. */
export interface DeliveryWorkload {
	object: DeliveryObjectRef;
	/** Images in the workload's Pod template: what Kubernetes was last told to run. */
	templateImages: string[];
	/** Pods the workload controls by owner UID. */
	pods: DeliveryPod[];
	podsTruncated: boolean;
	rollout: DeliveryRollout;
}

export interface DeliveryTrace {
	cluster: string;
	readAt: string;
	target: DeliveryObjectRef;
	identity: DeliveryIdentity;
	/** The target's owners up to the workload that carries the claims, by owner UID. */
	ownerChain: DeliveryObjectRef[];
	state: DeliveryState;
	/** One sentence that states only what the evidence below establishes. */
	summary: string;
	claims: DeliveryClaim[];
	/** More than one controller claims the same object. */
	claimsConflict: boolean;
	controllers: DeliveryController[];
	workloads: DeliveryWorkload[];
	gaps: DeliveryGap[];
}
