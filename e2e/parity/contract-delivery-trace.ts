import { noPayload, string, type StepParsers, withOptional } from "./contract-values";

/** Steps on the Delivery section of an open resource's Details tab. */
export const deliveryTraceSteps = {
	expectDelivery: (item) => ({ state: string(item.state), summary: string(item.summary) }),
	/** `inspect` names the object the blocker's button opens. `eligibleAt` is compared as an instant, whatever zone the client shows. */
	expectDeliveryBlocker: (item) => withOptional(
		{ title: string(item.title), message: string(item.message), evidence: string(item.evidence), inspect: string(item.inspect) },
		{ eligibleAt: item.eligibleAt === undefined ? undefined : string(item.eligibleAt) },
	),
	/** A listed blocker that no known change waits for. */
	expectDeliveryIdleBlocker: (item) => ({ title: string(item.title), message: string(item.message) }),
	inspectDeliveryBlocker: (item) => ({ inspect: string(item.inspect) }),
	expectDeliveryFact: (item) => ({ section: string(item.section), label: string(item.label), value: string(item.value), evidence: string(item.evidence) }),
	openDeliveryObject: (item) => ({ object: string(item.object) }),
	expectDeliveryNotOpenable: (item) => ({ object: string(item.object) }),
	expectDeliveryGap: (item) => ({ text: string(item.text) }),
	expectDeliveryFailure: (item) => ({ title: string(item.title) }),
	retryDelivery: noPayload,
	expectDeliveryFits: noPayload,
	/** A short form's button copies this full text. */
	expectDeliveryCopy: (item) => ({ label: string(item.label), value: string(item.value) }),
	/** The trace, on Details or in the Argo CD tab's pointer, names the UID it is about, because another object now has the opened name. */
	expectDeliveryDescribes: (item) => ({ uid: string(item.uid) }),
	/** The first hold on the Argo CD tab. `inspect` is absent when it is the open Application itself. */
	expectDeliveryPointer: (item) => withOptional(
		{ state: string(item.state), title: string(item.title), message: string(item.message) },
		{ inspect: item.inspect === undefined ? undefined : string(item.inspect) },
	),
	inspectDeliveryPointer: noPayload,
	showDelivery: noPayload,
	expectReplacedNotice: (item) => ({ opened: string(item.opened), live: string(item.live) }),
} satisfies StepParsers;
