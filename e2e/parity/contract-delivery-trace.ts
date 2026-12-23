import { noPayload, string, type StepParsers, withOptional } from "./contract-values";

/** Steps on the Delivery section of an open resource's Details tab. */
export const deliveryTraceSteps = {
	expectDelivery: (item) => ({ state: string(item.state), summary: string(item.summary) }),
	/** `inspect` names the object the blocker's button opens. `eligibleAt` is compared as an instant, whatever zone the client shows. */
	expectDeliveryBlocker: (item) => withOptional(
		{ title: string(item.title), message: string(item.message), evidence: string(item.evidence), inspect: string(item.inspect) },
		{ eligibleAt: item.eligibleAt === undefined ? undefined : string(item.eligibleAt) },
	),
	inspectDeliveryBlocker: (item) => ({ inspect: string(item.inspect) }),
	expectDeliveryFact: (item) => ({ section: string(item.section), label: string(item.label), value: string(item.value), evidence: string(item.evidence) }),
	openDeliveryObject: (item) => ({ object: string(item.object) }),
	expectDeliveryNotOpenable: (item) => ({ object: string(item.object) }),
	expectDeliveryGap: (item) => ({ text: string(item.text) }),
	expectDeliveryFailure: (item) => ({ title: string(item.title) }),
	retryDelivery: noPayload,
	expectDeliveryFits: noPayload,
	expectReplacedNotice: (item) => ({ opened: string(item.opened), live: string(item.live) }),
} satisfies StepParsers;
