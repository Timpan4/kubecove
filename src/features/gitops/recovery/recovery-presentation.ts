import type { RecoveryAction, RecoveryReport, RecoveryStage, RecoveryStageKind, RecoveryStageState, RecoveryVerdict } from "@/lib/recovery-types";

export const RECOVERY_VERDICTS = {
	recovered: "Recovered",
	completed: "Completed",
	inProgress: "In progress",
	notRecovered: "Still failing",
	superseded: "Superseded",
	unknown: "Not established",
} satisfies Record<RecoveryVerdict, string>;

const OPERATIONS = {
	argoSync: "Sync",
	argoRetry: "Retry recorded sync",
	argoRollback: "Rollback",
	argoTerminate: "Terminate operation",
	argoResourceAction: "Resource action",
	fluxReconcile: "Reconcile now",
	fluxSuspend: "Suspend",
	fluxResume: "Resume",
} satisfies Record<RecoveryAction, string>;

/** Names the operation a result belongs to, as its button does. */
export function recoveryOperationText(operation: { label?: string; request: { action: RecoveryAction } }, time: string): string {
	return `After ${operation.label ?? OPERATIONS[operation.request.action]}, ${time}`;
}

const STAGES = {
	accepted: "Request accepted",
	acknowledged: "Picked up by the controller",
	finished: "Operation finished",
	revision: "Revision applied",
	workload: "Workload recovered",
} satisfies Record<RecoveryStageKind, string>;

const STATES = {
	confirmed: "Confirmed",
	waiting: "Waiting",
	failed: "Failed",
	superseded: "Superseded",
	unknown: "Unknown",
	notApplicable: "Not applicable",
} satisfies Record<RecoveryStageState, string>;

export function recoveryStageText(stage: Pick<RecoveryStage, "kind" | "state">) {
	return { label: STAGES[stage.kind], state: STATES[stage.state] };
}

/**
 * Whether later reads are not expected to change the verdict. Nothing else ends the reading. Only a
 * failed Argo CD operation is final: a crashing Pod starts again within minutes, and Flux tries again.
 */
export function recoverySettled({ controller, verdict, stages }: Pick<RecoveryReport, "controller" | "verdict" | "stages">): boolean {
	if (verdict === "notRecovered") return controller.kind === "Application" && stages.some(({ kind, state }) => state === "failed" && (kind === "finished" || kind === "revision"));
	return verdict !== "inProgress" && verdict !== "unknown";
}

export function recoveryBadge(verdict: RecoveryVerdict | undefined): "default" | "secondary" | "destructive" | "outline" {
	if (verdict === "recovered" || verdict === "completed") return "default";
	if (verdict === "notRecovered") return "destructive";
	return verdict === "inProgress" ? "secondary" : "outline";
}
