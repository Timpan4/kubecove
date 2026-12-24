import { ARGO_RECOVERY_STATES } from "../../src/lib/tauri-dev-mock-argo-recovery";
import { boolean, count, noPayload, oneOf, string, strings, type StepParsers, withOptional } from "./contract-values";

const CONTROLS = ["Retry recorded sync", "Terminate operation", "Retry operation", "Retry state refresh"] as const;

/** Steps on recorded-sync retry, termination, server-reported resource actions and recovery evidence. */
export const argoRecoverySteps = {
	/** Scripts what Argo CD does next to Application tenant-ledger, before or after a review. */
	configureArgoRecovery: (item) => ({ state: oneOf(ARGO_RECOVERY_STATES, item.state, "an Argo recovery state") }),
	/** How many operations Argo CD received since the last setup. */
	expectArgoSubmissions: (item) => ({ count: count(item.count) }),
	/** Opens the review of an operation that acts on what Argo CD recorded or runs. */
	reviewArgoRecovery: (item) => ({ control: oneOf(["Retry recorded sync", "Terminate operation"], item.control, "a recovery operation") }),
	expectArgoRecoveryControl: (item) => ({ control: oneOf(CONTROLS, item.control, "a recovery control"), shown: boolean(item.shown), enabled: item.enabled === undefined ? true : boolean(item.enabled) }),
	/** The revision field under Sync options, with the reason when it is disabled. */
	expectArgoRevisionOverride: (item) => ({ enabled: boolean(item.enabled), note: string(item.note) }),
	/** Facts of the open review as `Label: value`, under their heading, and the note below them. */
	expectArgoReviewFacts: (item) => ({ section: oneOf(["Recorded sync settings", "Operation to terminate", "Resource action"], item.section, "a review section"), facts: strings(item.facts, false), note: string(item.note) }),
	/** One reported action of the selected managed resource. */
	expectArgoResourceAction: (item) => ({ name: string(item.name), enabled: boolean(item.enabled) }),
	reviewArgoResourceAction: (item) => ({ name: string(item.name), parameter: string(item.parameter), value: string(item.value) }),
	expectArgoResourceActionsText: (item) => ({ text: string(item.text) }),
	/** The recovery panel. `stages` are `Label: State` in order. `note` says that the reads go on after a failure. */
	expectRecovery: (item) => withOptional({ verdict: string(item.verdict), summary: string(item.summary), stages: strings(item.stages, false) }, { note: item.note === undefined ? undefined : string(item.note) }),
	/** The operation the recovery panel says its result belongs to. */
	expectRecoveryOperation: (item) => ({ operation: string(item.operation) }),
	checkRecoveryAgain: noPayload,
} satisfies StepParsers;
