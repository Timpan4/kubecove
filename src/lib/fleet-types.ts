import type { DeliveryObjectRef } from "./delivery-types";

/**
 * Fleet comparison, API compatibility and certificate expiry (ADR 0055).
 *
 * Each report describes one context, and every object carries the context it was read from.
 */

export type FleetArea = "version" | "workloads" | "nodes" | "requests" | "certificates" | "caBundles" | "tlsSecrets" | "apis" | "apiObjects";
export type FleetCoverageState = "complete" | "partial" | "unavailable" | "notRequested" | "notInstalled";
export type FleetGapReason = "denied" | "unreachable" | "failed" | "truncated" | "unreadable";

/** What was read of one area. `gaps` says what is missing from it. */
export interface FleetCoverage {
	area: FleetArea;
	state: FleetCoverageState;
	/** Objects that were read. Absent when nothing answered, which is not zero. */
	known?: number;
}

export interface FleetGap {
	area: FleetArea;
	/** The verb and resource, such as `list deployments.apps`. */
	permission: string;
	/** Absent means the whole context. */
	namespace?: string;
	reason: FleetGapReason;
	message: string;
}

/** Who manages an object, from its own labels and annotations. */
export interface FleetOwner {
	/** `Application`, `Kustomization`, `HelmRelease` or `Helm release`. */
	kind: string;
	namespace?: string;
	name: string;
}

export interface FleetVersion {
	gitVersion: string;
	/** `1.34`. Absent when the version has another shape. */
	minor?: string;
}

export type FleetWorkloadState = "available" | "unavailable" | "scaledToZero" | "unknown";

export interface FleetWorkload {
	object: DeliveryObjectRef;
	owner?: FleetOwner;
	/** Available replicas. */
	available: number;
	desired: number;
	state: FleetWorkloadState;
}

/** One workload of a well-known add-on. Several workloads can share `id`. */
export interface FleetAddOn {
	/** Stable across contexts, such as `cert-manager`. */
	id: string;
	name: string;
	version?: string;
	versionSource: "imageTag" | "versionLabel" | "digestOnly" | "unavailable";
	workload: FleetWorkload;
}

/** The workloads that were read. The coverage of `workloads` says what is missing. */
export interface FleetWorkloadCounts {
	available: number;
	unavailable: number;
	scaledToZero: number;
	unknown: number;
}

export interface FleetNodeResource {
	/** `cpu` or `memory`. */
	resource: string;
	allocatable: string;
	/** What Pods request, not what they use. Absent when not every Pod could be read. */
	requested?: string;
	requestedPercent?: number;
}

export interface FleetNodes {
	total: number;
	ready: number;
	cordoned: number;
	/** Nodes that report memory, disk or PID pressure. */
	underPressure: number;
	kubeletVersions: { version: string; count: number }[];
	resources: FleetNodeResource[];
}

export type FleetCertificateSource = "certManager" | "caBundle" | "tlsSecret";
export type FleetCertificateState = "valid" | "expiring" | "expired" | "unreadable";

/** When a certificate ends. The backend sends no certificate bytes, subject or key. */
export interface FleetCertificate {
	source: FleetCertificateSource;
	object: DeliveryObjectRef;
	owner?: FleetOwner;
	/** The webhook in the object, when it has several. */
	entry?: string;
	/** First end in the chain of a TLS Secret, last end in a `caBundle`. */
	notAfter?: string;
	/** Whole days from the read, negative after the end. */
	daysLeft?: number;
	state: FleetCertificateState;
}

export type FleetFindingKind = "workloadUnavailable" | "nodeNotReady" | "nodePressure" | "certificateExpired" | "certificateExpiring";

/** One problem and the one object it is about. Opening it opens that object in its own context. */
export interface FleetFinding {
	kind: FleetFindingKind;
	severity: "critical" | "warning";
	object: DeliveryObjectRef;
	owner?: FleetOwner;
	message: string;
}

/** What one context reports now. A context that did not answer at all is an error instead. */
export interface FleetContextReport {
	cluster: string;
	readAt: string;
	version?: FleetVersion;
	workloads: FleetWorkloadCounts;
	addOns: FleetAddOn[];
	nodes?: FleetNodes;
	/** Soonest end first. */
	certificates: FleetCertificate[];
	/** Worst first. */
	findings: FleetFinding[];
	/** Entries left out of the capped lists above. */
	findingsOmitted: number;
	certificatesOmitted: number;
	coverage: FleetCoverage[];
	gaps: FleetGap[];
}

/** A trace of one client that used an API version. It can be old, and the client can be gone. */
export interface FleetApiEvidence {
	basis: "managedFields" | "lastApplied";
	object: DeliveryObjectRef;
	owner?: FleetOwner;
	/** The field manager, for `managedFields`. */
	manager?: string;
	recordedAt?: string;
}

/** `served`, `kindInstalled`, `storedObjects` and `evidence` are four separate facts. */
export interface FleetApi {
	apiVersion: string;
	kind: string;
	/** What the target version does with it. */
	change: "removed" | "deprecated";
	deprecatedIn: string;
	removedIn?: string;
	/** The API version to move to, when Kubernetes names one. */
	replacement?: string;
	/** Whether discovery lists this API version. This says nothing about use. */
	served: "served" | "notServed" | "unknown";
	/** Whether any version of the kind is served. Absent when discovery did not answer. */
	kindInstalled?: boolean;
	/** Objects read through any version. Absent when none could be read. Not evidence of use. */
	storedObjects?: number;
	/** Whether every object of the kind was read. */
	objectsComplete: boolean;
	evidence: FleetApiEvidence[];
	/** Objects with evidence, including those left out of the capped `evidence`. */
	evidenceObjects: number;
}

/** How one context fits a Kubernetes version it could be upgraded to. */
export interface FleetApiReport {
	cluster: string;
	readAt: string;
	currentVersion?: FleetVersion;
	/** The minor version the report is about, such as `1.35`. */
	targetVersion: string;
	/** The last minor version the bundled table covers. A later target can remove more. */
	tableVersion: string;
	/** Changes that this context serves or has evidence for, removals first. */
	apis: FleetApi[];
	coverage: FleetCoverage[];
	gaps: FleetGap[];
}

export type FleetDifferenceState = "same" | "different" | "onlyBaseline" | "onlyContext" | "unknown";

export interface FleetDifference {
	topic: "kubernetes" | "kubelet" | "addOn";
	label: string;
	/** Every version found, joined with a comma. */
	baseline?: string;
	context?: string;
	/** `unknown` when a missing read could change the answer. */
	state: FleetDifferenceState;
}

/** What the user assigned to a context. It groups and filters the display and selects no target. */
export interface FleetContextLabels {
	environment?: string;
	team?: string;
}
