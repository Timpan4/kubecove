import type { PrinterCell } from "./printer-columns";

// Mirrors `rust/crates/models/src/profile.rs`.

export interface ProfileTarget {
	apiVersion: string;
	kind: string;
	namespace?: string;
	name: string;
	uid?: string;
	/** IDs of the profiles that are off. Nothing is read for them. */
	disabled?: string[];
}

/** A bundled profile, as Settings lists it. */
export interface ProfileSummary {
	id: string;
	title: string;
	/** The `group/version` of each version it covers. */
	apiVersions: string[];
	kind: string;
}

export type ProfileSupport = "ready" | "partial" | "notServed" | "versionMismatch" | "unknown";

export type ProfileReadState = "allowed" | "denied" | "notServed" | "unknown";

/** Whether a context has what a profile needs, checked without reading any object. */
export interface ProfileCompatibility {
	id: string;
	cluster: string;
	checkedAt: string;
	support: ProfileSupport;
	summary: string;
	servedVersions: string[];
	/** Empty unless the cluster serves a version the profile covers. */
	reads: { label: string; permission: string; state: ProfileReadState; message?: string }[];
	/** What was not checked. */
	notes: string[];
}

/** What a bundled profile shows for one object, or what leads to a workload. */
export interface ResourceProfile {
	title: string;
	readAt: string;
	/** Why only the generic view shows. The lists are empty then. */
	fallback?: string;
	conditions: ProfileCondition[];
	facts: ProfileFact[];
	links: ProfileLink[];
	/** Reads that were denied, failed or cut short. */
	notes: string[];
}

export type ProfileTone = "good" | "attention" | "neutral";

export interface ProfileCondition {
	type: string;
	/** Absent when the object does not report the condition. */
	status?: string;
	tone: ProfileTone;
	reason?: string;
	message?: string;
	/** Reported for an earlier generation of the object. */
	stale?: boolean;
}

export interface ProfileFact {
	label: string;
	/** Empty when the object does not set the field. */
	values: PrinterCell[];
	omitted: number;
}

export type ProfileLinkState =
	| "found"
	| "missing"
	| "denied"
	| "replaced"
	| "unowned"
	| "unsupported"
	| "unavailable"
	| "notSet";

export interface ProfileLink {
	label: string;
	object?: ProfileObject;
	state: ProfileLinkState;
	message?: string;
	/** Whether the linked object works, on a link from a workload. */
	condition?: ProfileCondition;
}

/** `uid` comes only from a live read, so an object with one can be opened. */
export interface ProfileObject {
	cluster: string;
	apiVersion: string;
	kind: string;
	/** Set for a custom kind. */
	plural?: string;
	namespace?: string;
	name: string;
	uid?: string;
}
