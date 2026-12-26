import { PLAN_STATES } from "../../src/lib/tauri-dev-mock-plans";
import type { JsonObject } from "../../src/lib/types";
import { boolean, count, isString, noPayload, oneOf, plainString, string, strings, type StepParsers, withOptional } from "./contract-values";

/** Plan object lines read `<Operation> <Kind> <namespace>/<name>: <state>`. */
const objectRow = (item: JsonObject) => {
	if (!isString(item.namespace)) throw new Error("Expected namespace");
	return { kind: string(item.kind), name: string(item.name), namespace: item.namespace };
};

/** Multi-object reviewed Plans (ADR 0045) and Node drain (ADR 0046). */
export const plansSteps = {
	/** Scripts the backend, before a review or while a run waits. */
	configurePlans: (item) => ({ state: oneOf(PLAN_STATES, item.state, "a Plan state") }),
	/** How many runs the backend started since the last setup. */
	expectPlanStarts: (item) => ({ count: count(item.count) }),

	/** Toggles the checkbox of one row. `range` holds Shift. `key` focuses the box and presses Space. */
	toggleRowSelection: (item) => withOptional(objectRow(item), {
		range: item.range === undefined ? undefined : boolean(item.range),
		key: item.key === undefined ? undefined : oneOf(["Space"] as const, item.key, "a selection key"),
	}),
	/** Shift+Arrow on the focused checkbox, which takes the next row along. */
	extendRowSelection: (item) => ({ key: oneOf(["ArrowDown", "ArrowUp"] as const, item.key, "an arrow key") }),
	/** The header checkbox: the rows on this page only. */
	toggleShownRows: noPayload,
	/** "Select all N matching", with the exact count in its label. */
	selectMatchingRows: (item) => ({ count: count(item.count) }),
	clearRowSelection: noPayload,
	/** `text` is the count line. Empty means that the bar is hidden. */
	expectRowSelection: (item) => ({ text: plainString(item.text) }),
	expectRowSelected: (item) => ({ ...objectRow(item), selected: boolean(item.selected) }),
	/** A row without a UID has a disabled checkbox. */
	expectRowNotSelectable: objectRow,
	/** `labels` are all actions in order. `reason` shows when there is none. */
	expectBulkActions: (item) => withOptional({ labels: strings(item.labels, true) }, { reason: item.reason === undefined ? undefined : string(item.reason) }),
	reviewBulkAction: (item) => ({ label: string(item.label) }),

	/** Opens the details of a Node row. */
	openNode: (item) => ({ name: string(item.name) }),
	setDrainOption: (item) => ({ label: string(item.label), checked: boolean(item.checked) }),
	setDrainSeconds: (item) => ({ label: string(item.label), value: plainString(item.value) }),
	expectDrainError: (item) => ({ text: string(item.text) }),
	reviewNodeDrain: noPayload,

	/** `confirm` is the label of the confirm button. Without it nothing can be confirmed and `blocked` says why. */
	expectPlanReview: (item) => withOptional(
		{ title: string(item.title), context: string(item.context), summary: string(item.summary) },
		{ confirm: item.confirm === undefined ? undefined : string(item.confirm), blocked: item.blocked === undefined ? undefined : string(item.blocked) },
	),
	/** Every object in execution order. */
	expectPlanObjects: (item) => ({ objects: strings(item.objects, false) }),
	/** Every note below one object, in order. */
	expectPlanNotes: (item) => ({ object: string(item.object), notes: strings(item.notes, false) }),
	/** Opens the diff of one object and expects these changed lines, without the leading spaces. */
	expectPlanDiff: (item) => ({ object: string(item.object), lines: strings(item.lines, false) }),
	setPlanFailurePolicy: (item) => ({ policy: oneOf(["Stop", "Continue"] as const, item.policy, "a failure policy") }),
	expectPlanFailurePolicy: (item) => ({ policy: oneOf(["Stop", "Continue"] as const, item.policy, "a failure policy") }),
	/** Presses the confirm button twice at once. Only one start may arrive. */
	confirmPlan: (item) => ({ label: string(item.label) }),
	/** The review or the start failed, and nothing runs. */
	expectPlanError: (item) => ({ text: string(item.text) }),
	/** Cancel, Hide or Close. The dialog goes away. */
	closePlan: noPayload,

	/** `summary` is the count line. */
	expectPlanRun: (item) => ({ title: string(item.title), state: string(item.state), summary: string(item.summary) }),
	expectPlanResults: (item) => ({ objects: strings(item.objects, false) }),
	expectPlanMessage: (item) => ({ object: string(item.object), text: string(item.text) }),
	expectPlanAdvice: (item) => ({ text: string(item.text) }),
	stopPlan: noPayload,
	/** The line outside the dialog. */
	expectPlanNotice: (item) => ({ name: string(item.name), state: string(item.state) }),
	openPlanRun: noPayload,
} satisfies StepParsers;
