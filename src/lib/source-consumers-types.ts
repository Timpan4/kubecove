import type { DeliveryBasis, DeliveryEvidence, DeliveryGap, DeliveryIdentity, DeliveryObjectRef, DeliveryProvider, DeliveryRevision } from "./delivery-types";

/** Mirrors `rust/crates/models/src/source_consumers.rs`: everything that takes content from one source. */

/** A Flux source object, or the Argo CD Application or ApplicationSet that declares a repository. */
export interface SourceConsumersTarget {
	kind: string;
	namespace: string;
	name: string;
	/** The object the user is looking at. Another live UID is reported as replaced. */
	uid?: string;
}

/** Where to look. Pass only what the workspace permits. */
export interface SourceConsumersScope {
	/** Contexts besides the source's own, matched by repository address. */
	contexts: string[];
	/** Read when a context denies a list across all namespaces. */
	namespaces: string[];
}

export interface SourceOrigin {
	/** Without credentials. */
	label: string;
	path?: string;
	chart?: string;
	/** The branch, tag or version it follows. */
	configured?: DeliveryRevision;
	/** The revision consumers are compared with. */
	available?: DeliveryRevision;
}

export type SourceRevisionState =
	/** Every step from the source to this consumer reports the revision its input offers. */
	| "has"
	/** This consumer, or one it takes content from, reports another revision. */
	| "lacks"
	/** The reports do not settle it. The consumer's note says why. */
	| "unknown";

export interface SourceConsumer {
	provider: DeliveryProvider;
	object: DeliveryObjectRef;
	/** What it takes content from: the source, or the consumer before it in the chain. */
	via: DeliveryObjectRef;
	/** 1 for a direct consumer. */
	depth: number;
	/** `inferred` when any step to it matches only a repository address. */
	basis: DeliveryBasis;
	/** The fields that link it to `via`, the strongest first. */
	links: DeliveryEvidence[];
	/** The normalised address behind an inferred match. */
	repository?: string;
	/** How its path, chart or target revision differs from the source's, in the same repository. */
	differs?: string;
	/** The ApplicationSet that owns this Application, by UID. */
	generatedBy?: DeliveryObjectRef;
	/** The revision it last applied, or took from its input. */
	applied?: DeliveryRevision;
	revisionState: SourceRevisionState;
	revisionNote?: string;
}

export type SourceCoverageState =
	| "complete"
	/** Some lists were denied, failed or were cut. The gaps name them. */
	| "incomplete"
	/** No object there can refer to this source. */
	| "notSearched";

export interface SourceContextCoverage {
	cluster: string;
	state: SourceCoverageState;
	gaps: DeliveryGap[];
}

export interface SourceConsumers {
	readAt: string;
	source: DeliveryObjectRef;
	identity: DeliveryIdentity;
	origins: SourceOrigin[];
	/** Each chain in order, so a consumer follows the one it takes content from. */
	consumers: SourceConsumer[];
	/** Consumers found, of which `consumers` holds the first. */
	total: number;
	/** Steps that were followed from the source. */
	depthLimit: number;
	/** The source's own context first. */
	coverage: SourceContextCoverage[];
	/** False when a consumer may be missing from the list. */
	complete: boolean;
	/** One sentence that states only what was read. */
	summary: string;
	/** Gaps that belong to no single context. */
	gaps: DeliveryGap[];
}
