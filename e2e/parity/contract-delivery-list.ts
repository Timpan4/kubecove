import { DELIVERY_LIST_MODES } from "../../src/lib/tauri-dev-mock-delivery-list";
import { type StepParsers, count, noPayload, type object, oneOf, string, strings } from "./contract-values";

const identity = (item: ReturnType<typeof object>) => ({
	context: string(item.context), kind: string(item.kind), namespace: string(item.namespace), name: string(item.name),
});

export const deliveryListSteps = {
	/** Through the sidebar row or the button on the GitOps page. */
	openDeliveries: (item) => ({ from: oneOf(["sidebar", "page"] as const, item.from, "an entry point") }),
	leaveDeliveries: noPayload,
	expectDeliveryHeadline: (item) => ({ text: string(item.text) }),
	expectDeliveryTotals: (item) => ({ text: string(item.text) }),
	expectDeliveryCut: (item) => ({ text: string(item.text) }),
	/** The coverage of one context: its summary and every gap, exactly. */
	expectDeliveryCoverage: (item) => ({ context: string(item.context), summary: string(item.summary), gaps: strings(item.gaps, true) }),
	groupDeliveries: (item) => ({ by: oneOf(["Problem", "Context", "Owner"] as const, item.by, "a grouping") }),
	/** Scrolls to the group header. */
	expectDeliveryGroup: (item) => ({ label: string(item.label), count: count(item.count) }),
	/** Scrolls to the row. `facts` are parts of its accessible name. */
	expectDeliveryRow: (item) => ({ ...identity(item), uid: string(item.uid), facts: strings(item.facts, false) }),
	openDeliveryRow: identity,
	/** Switches the mock lists and presses Refresh. */
	refreshDeliveries: (item) => ({ mode: oneOf(DELIVERY_LIST_MODES, item.mode, "a delivery list mode") }),
} satisfies StepParsers;
