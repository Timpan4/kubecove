import { noPayload, string, type StepParsers, withOptional } from "./contract-values";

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
	/** Starts with the instant the client shows in its own zone. */
	expectProfileTime: (item) => ({ label: string(item.label), time: string(item.time) }),
	openProfileObject: (item) => ({ object: string(item.object) }),
	expectProfileNotOpenable: (item) => ({ object: string(item.object) }),
	expectProfileFits: noPayload,
} satisfies StepParsers;
