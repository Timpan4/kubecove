import type { RecoveryReport, RecoveryStageKind } from "../../src/lib/recovery-types";

/** The refusal of a review whose object got a new resourceVersion. It comes before the write, and Argo CD and Flux rewrite status often enough to cause it. */
export function isStaleReview(message: string) {
	return /changed since (?:operation |the )?review|changed since (?:it|the action|the create) was reviewed|identity changed before|object has been modified|newer version/i.test(message);
}

/**
 * Submits one reviewed operation. Only a stale refusal gets another attempt, with a new review: nothing was
 * written. Any other error, above all a lost answer, ends it.
 */
export async function submitReviewed<Review, Result>(review: () => Promise<Review>, submit: (review: Review) => Promise<Result>, attempts = 6) {
	for (let attempt = 1; ; attempt += 1) {
		const reviewed = await review();
		try {
			return { reviewed, result: await submit(reviewed) };
		} catch (error) {
			if (attempt >= attempts || !isStaleReview(String(error))) throw error;
		}
	}
}

export type LiveDeployment = {
	metadata: { generation?: number };
	spec: { replicas?: number };
	status?: { observedGeneration?: number; replicas?: number; updatedReplicas?: number; readyReplicas?: number };
};
export type LivePod = { metadata: { uid: string; deletionTimestamp?: string }; status?: { conditions?: { type: string; status: string }[] } };

const isReady = (pod: LivePod) => !pod.metadata.deletionTimestamp && (pod.status?.conditions?.some(({ type, status }) => type === "Ready" && status === "True") ?? false);

/** Whether the rollout finished on Pods that did not exist before the operation. Read with kubectl, never from KubeCove. */
export function newPodsReady(deployment: LiveDeployment, pods: LivePod[], previousUids: readonly string[]) {
	const wanted = deployment.spec.replicas ?? 1;
	const { observedGeneration = 0, replicas = 0, updatedReplicas = 0, readyReplicas = 0 } = deployment.status ?? {};
	const fresh = pods.filter((pod) => isReady(pod) && !previousUids.includes(pod.metadata.uid));
	return observedGeneration >= (deployment.metadata.generation ?? 0) && replicas === wanted && updatedReplicas === wanted && readyReplicas === wanted && fresh.length >= wanted;
}

export function stageState(report: RecoveryReport, kind: RecoveryStageKind) {
	const stage = report.stages.find((candidate) => candidate.kind === kind);
	if (!stage) throw new Error(`the recovery report has no ${kind} stage`);
	return stage.state;
}

/** Any verdict that a user would read as success. */
export const claimsSuccess = (report: Pick<RecoveryReport, "verdict">) => report.verdict === "recovered" || report.verdict === "completed";

/** At one read a second, longer than a controller needs to replace the state it reported before. */
const finalReads = 30;

/**
 * Whether the reads ended on one final verdict. A single read proves nothing: "notRecovered" can still
 * become "recovered", so a client reads on after a failed workload, but a lab that waits for another
 * verdict gives up. "inProgress" and "unknown" are never final.
 */
export function staysFinal(reports: readonly Pick<RecoveryReport, "verdict">[]) {
	const last = reports.at(-1);
	return last !== undefined && reports.length >= finalReads && last.verdict !== "inProgress" && last.verdict !== "unknown" && reports.slice(-finalReads).every(({ verdict }) => verdict === last.verdict);
}

type ArgoEvent = { reason?: string; source?: { component?: string }; involvedObject?: { uid?: string } };

/** Argo CD's controller writes one event for each operation it finishes, whoever asked for it. */
export function finishedArgoOperations(events: ArgoEvent[], uid: string) {
	return events.filter((event) => event.reason === "OperationCompleted" && event.source?.component === "argocd-application-controller" && event.involvedObject?.uid === uid).length;
}

/** Flux's own count of the reconciliations it ran for a Kustomization. */
export function fluxReconciliations(status: { history?: { totalReconciliations?: number }[] } | undefined) {
	return (status?.history ?? []).reduce((total, { totalReconciliations = 0 }) => total + totalReconciliations, 0);
}
