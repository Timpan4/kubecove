import { type StepParsers, count, noPayload, oneOf, string } from "./contract-values";

export const compareSteps = {
	openComparison: noPayload,
	chooseComparison: (item) => ({
		context: string(item.context),
		namespace: string(item.namespace),
		name: string(item.name),
	}),
	runComparison: noPayload,
	refreshComparison: noPayload,
	expectComparisonChanged: (item) => ({
		focused: string(item.focused),
		compared: string(item.compared),
		namespace: string(item.namespace),
		name: string(item.name),
		kind: string(item.kind),
		before: count(item.before),
		after: count(item.after),
	}),
	expectComparisonCopies: (item) => ({ left: string(item.left), right: string(item.right) }),
	expectComparisonHidden: noPayload,
	expectComparisonUnavailable: (item) => ({
		context: string(item.context),
		reason: oneOf(["denied", "missing", "stale"], item.reason, "a comparison failure"),
	}),
	closeComparison: noPayload,
} satisfies StepParsers;
