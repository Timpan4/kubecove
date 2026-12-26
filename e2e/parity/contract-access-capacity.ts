import { ACCESS_CAPACITY_STATES } from "../../src/lib/tauri-dev-mock-access-capacity";
import { noPayload, oneOf, string, strings, type StepParsers } from "./contract-values";

const DECISIONS = ["Allowed", "Denied", "Not allowed", "Not decided"] as const;

/** Parity steps. Access explanation, the capacity chain and grouped topology. */
export const accessCapacitySteps = {
	/** Scripts what the next access explanation or capacity chain reads. */
	configureAccessCapacity: (item) => ({ state: oneOf(ACCESS_CAPACITY_STATES, item.state, "an access and capacity state") }),
	/** "Explain access" in a permission error. */
	explainAccess: noPayload,
	/** "Check again" reads a new decision. */
	recheckAccess: noPayload,
	/** "Explain access" on the RBAC page, for the action in the form. */
	explainRbacAction: noPayload,
	/** The form names another action, so the last answer is gone until the user asks again. */
	expectNoAccessDecision: noPayload,
	expectAccessDecision: (item) => ({
		decision: oneOf([...DECISIONS, ...DECISIONS.map((value) => `Previous decision: ${value}` as const)], item.decision, "an access decision"),
		operation: string(item.operation),
		summary: string(item.summary),
	}),
	/** "Check again" failed with `error`. The decision that still shows is named as older, with its time. */
	expectOlderAccessDecision: (item) => ({ error: string(item.error) }),
	/** One binding or role with its label and every line, in order. */
	expectAccessEvidence: (item) => ({ title: string(item.title), label: string(item.label), lines: strings(item.lines, false) }),
	/** Every gap of the explanation, in order. */
	expectAccessGaps: (item) => ({ texts: strings(item.texts, false) }),
	/** "Explain capacity" or "Refresh capacity" in Details. */
	explainCapacity: noPayload,
	refreshCapacity: noPayload,
	/** Opens "Evidence", which holds every block except the findings, the chain and what is not known. */
	openCapacityEvidence: noPayload,
	/** The line that names the blocks Diagnosis already shows. Its link moves the focus there. */
	followCapacityDiagnosis: (item) => ({ text: string(item.text) }),
	/** Every row of one block, in order, each as `Label: value`. */
	expectCapacityBlock: (item) => ({ title: string(item.title), rows: strings(item.rows, false) }),
	/** One value of the explanation, for a block whose other rows hold local times. */
	expectCapacityText: (item) => ({ text: string(item.text) }),
	/** The block is not there, also not in closed evidence. */
	expectNoCapacityBlock: (item) => ({ title: string(item.title) }),
	/** Opens the object of a row by the button's accessible name, such as `Open ResourceQuota compute-limits`. */
	openCapacityObject: (item) => ({ label: string(item.label) }),
} satisfies StepParsers;
