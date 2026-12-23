import { noPayload, oneOf, string, strings, type StepParsers, withOptional } from "./contract-values";

const side = <Value>(value: Value) => oneOf(["This copy", "Selected copy"], value, "a compared copy");

/** Steps on the delivery comparison of two copies, above their YAML diff. */
export const deliveryCompareSteps = {
	/** What both run, or which is behind. `lines` are some of the lines below the headline. */
	expectDeliveryComparison: (item) => ({ headline: string(item.headline), lines: strings(item.lines, true) }),
	/** One side by role and exact context. `texts` are facts it shows. */
	expectDeliverySide: (item) => withOptional(
		{ side: side(item.side), context: string(item.context), texts: strings(item.texts, true) },
		{ state: item.state === undefined ? undefined : string(item.state) },
	),
	/** Opens the object that a side's blocker names, in that side's context. */
	inspectDeliverySideBlocker: (item) => ({ side: side(item.side), context: string(item.context), inspect: string(item.inspect) }),
	expectNoDeliveryComparison: noPayload,
	expectDeliveryComparisonFits: noPayload,
} satisfies StepParsers;
