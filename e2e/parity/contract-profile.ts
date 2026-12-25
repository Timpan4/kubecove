import { noPayload, oneOf, string, type StepParsers, withOptional } from "./contract-values";

const SUPPORT = ["Ready", "Partly readable", "No CRD", "Version not covered", "Not checked"] as const;
const READS = ["Allowed", "Denied", "Not served", "Not checked"] as const;

/** Steps on the profile section of an open resource's Details tab, which a workload shows as related objects. */
export const profileSteps = {
	/** `text` is a line of its own, such as why the generic view shows. */
	expectProfile: (item) => withOptional({ title: string(item.title) }, { text: item.text === undefined ? undefined : string(item.text) }),
	expectNoProfile: noPayload,
	/** The row with this label, and with this value when it has one. `warning` is a second badge beside the first. */
	expectProfileRow: (item) => withOptional(
		{ label: string(item.label) },
		{
			value: item.value === undefined ? undefined : string(item.value),
			badge: item.badge === undefined ? undefined : string(item.badge),
			warning: item.warning === undefined ? undefined : string(item.warning),
			note: item.note === undefined ? undefined : string(item.note),
		},
	),
	expectNoProfileRow: (item) => ({ label: string(item.label) }),
	/** Starts with the instant the client shows in its own zone. */
	expectProfileTime: (item) => ({ label: string(item.label), time: string(item.time) }),
	openProfileObject: (item) => ({ object: string(item.object) }),
	expectProfileNotOpenable: (item) => ({ object: string(item.object) }),
	expectProfileFits: noPayload,
	refreshProfile: noPayload,
	/** Removes the CRD of the profile with this id from the cluster, or restores it without one. */
	configureProfiles: (item) => withOptional({}, { removedCrd: item.removedCrd === undefined ? undefined : string(item.removedCrd) }),
	/** Settings: asks the open context what it has of a profile's reads. `profile` is a title. */
	checkProfile: (item) => ({ profile: string(item.profile) }),
	expectProfileSupport: (item) => ({ profile: string(item.profile), support: oneOf(SUPPORT, item.support, "a support state"), text: string(item.text) }),
	/** One read of the last check, by its permission. */
	expectProfileRead: (item) => withOptional(
		{ profile: string(item.profile), permission: string(item.permission), state: oneOf(READS, item.state, "a read state") },
		{ note: item.note === undefined ? undefined : string(item.note) },
	),
} satisfies StepParsers;
