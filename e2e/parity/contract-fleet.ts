import { FLEET_STATES } from "../../src/lib/tauri-dev-mock-fleet";
import type { JsonObject } from "../../src/lib/types";
import { count, noPayload, oneOf, plainString, string, strings, type StepParsers, withOptional } from "./contract-values";

/** An exact object. A cluster-scoped one has no namespace. */
const identity = (item: JsonObject) => withOptional(
	{ context: string(item.context), kind: string(item.kind), name: string(item.name) },
	{ namespace: item.namespace === undefined ? undefined : string(item.namespace) },
);
const optionalText = (value: JsonObject[string]) => (value === undefined ? undefined : plainString(value));

/** Steps of the Fleet page (ADR 0055). */
export const fleetSteps = {
	/** Scripts what the contexts answer. Reads that are already shown stay until `refreshFleet`. */
	configureFleet: (item) => ({ state: oneOf(FLEET_STATES, item.state, "a fleet state") }),
	/** Compare contexts, on the workspace overview. */
	openFleet: noPayload,
	leaveFleet: noPayload,
	refreshFleet: noPayload,
	/** The line that says how many contexts answered, and whether something is missing. */
	expectFleetHeadline: (item) => ({ text: string(item.text) }),
	/** One context's card. `facts` read `Label: value`, and each must show. */
	expectFleetContext: (item) => ({ context: string(item.context), facts: strings(item.facts, false) }),
	/** A context without a report shows why, and no counts. */
	expectFleetContextState: (item) => ({ context: string(item.context), text: string(item.text) }),
	/** Every missing read of one context, exactly and in order. */
	expectFleetGaps: (item) => ({ context: string(item.context), gaps: strings(item.gaps, true) }),
	/** An empty text clears the label. */
	setFleetLabels: (item) => withOptional(
		{ context: string(item.context) },
		{ environment: optionalText(item.environment), team: optionalText(item.team) },
	),
	groupFleet: (item) => ({ by: oneOf(["None", "Environment", "Team"] as const, item.by, "a fleet grouping") }),
	expectFleetGroup: (item) => ({ label: string(item.label), contexts: strings(item.contexts, false) }),
	/** `All contexts` shows every context again. */
	filterFleet: (item) => ({ group: string(item.group) }),
	expectFleetContexts: (item) => ({ contexts: strings(item.contexts, false) }),
	/** The page offers no selection and no operation. */
	expectFleetReadOnly: noPayload,
	chooseFleetBaseline: (item) => ({ context: string(item.context) }),
	/** Every line of one context against the baseline, exactly and in order. */
	expectFleetComparison: (item) => ({ context: string(item.context), lines: strings(item.lines, false) }),
	expectFleetFindingCount: (item) => ({ count: count(item.count) }),
	/** No findings in an incomplete read: the heading has no number, and `note` says what was not read. */
	expectFleetFindingsIncomplete: (item) => ({ note: string(item.note) }),
	/** `facts` are parts of the row's accessible name. */
	expectFleetFinding: (item) => ({ ...identity(item), facts: strings(item.facts, false) }),
	openFleetFinding: identity,
	/** Asks for the TLS Secret dates of every shown context, and confirms. */
	readFleetTlsSecrets: noPayload,
	expectFleetCertificate: (item) => ({ ...identity(item), facts: strings(item.facts, false) }),
	/** Without a version, each context is checked against the minor version after its own. */
	checkFleetApis: (item) => withOptional({}, { version: item.version === undefined ? undefined : string(item.version) }),
	/** The line of one context, which names its target version. */
	expectFleetApiSummary: (item) => ({ context: string(item.context), text: string(item.text) }),
	/** One API version. `facts` read `Label: value`, and `evidence` is every line, in order. */
	expectFleetApi: (item) => ({
		context: string(item.context), api: string(item.api), facts: strings(item.facts, false), evidence: strings(item.evidence, true),
	}),
	openFleetEvidence: (item) => ({ ...identity(item), api: string(item.api) }),
} satisfies StepParsers;
