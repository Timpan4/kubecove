import type { PrinterCell } from "./printer-columns";

// Mirrors `rust/crates/models/src/profile.rs`.

export interface ProfileTarget {
	apiVersion: string;
	kind: string;
	namespace?: string;
	name: string;
	uid?: string;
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
