import { createFiniteReadRequest } from "@/lib/finite-read-lifecycle";
import type { DeliveryObjectRef } from "@/lib/delivery-types";
import type { RecoveryAction, RecoverySnapshot, RecoveryTarget } from "@/lib/recovery-types";
import { getRecoverySnapshot, type TauriClient } from "@/lib/tauri";
import type { ArgoApplicationInspector, ArgoOperationAction, ArgoOperationPreflight, ArgoOperationRequest } from "@/lib/types";
import type { FollowedOperation } from "./recovery/recovery-tracker";

/** What to observe after a reviewed operation, before its snapshot is read. */
export interface ArgoRecoveryPlan {
	clusterContext: string;
	kubeconfigEnvVar?: string;
	target: RecoveryTarget;
	action: RecoveryAction;
	intendedRevisions: string[];
	reviewedSync?: unknown;
	label?: string;
	workload?: DeliveryObjectRef;
}

const ACTIONS = {
	sync: "argoSync",
	retry: "argoRetry",
	rollback: "argoRollback",
	terminate: "argoTerminate",
	resourceAction: "argoResourceAction",
	refresh: null,
	hardRefresh: null,
} as const satisfies Record<ArgoOperationAction, RecoveryAction | null>;

/** A refresh changes nothing to recover, so it has no plan. */
export function argoRecoveryPlan(review: ArgoOperationPreflight, before: ArgoApplicationInspector, workload?: DeliveryObjectRef): ArgoRecoveryPlan | null {
	const request = review.reviewedRequest;
	const action = request && ACTIONS[request.action];
	if (!action) return null;
	const { apiVersion, namespace, name, uid, context } = request.application;
	if (!uid || !namespace) return null;
	return {
		clusterContext: request.clusterContext ?? context ?? "",
		kubeconfigEnvVar: request.kubeconfigEnvVar ?? undefined,
		target: { apiVersion: apiVersion ?? "argoproj.io/v1alpha1", kind: "Application", namespace, name, uid },
		action,
		intendedRevisions: intendedRevisions(request, review, before),
		reviewedSync: action === "argoSync" || action === "argoRetry" ? request.syncPayload ?? undefined : undefined,
		label: action === "argoResourceAction" ? request.resourceAction ?? undefined : undefined,
		workload: action === "argoTerminate" ? undefined : workload,
	};
}

/** A branch or tag never equals the commit that Argo CD reports, so only commits can be compared. */
function intendedRevisions(request: ArgoOperationRequest, review: ArgoOperationPreflight, before: ArgoApplicationInspector): string[] {
	if (request.action === "terminate" || request.action === "resourceAction") return [];
	const history = request.action === "rollback" ? before.history.find((entry) => entry.id === request.historyId) : undefined;
	const several = history?.revisions ?? review.recordedSync?.revisions ?? [];
	const named = several.length ? several : [history?.revision ?? request.revision ?? ""];
	const commits = named.map((revision) => /^([0-9a-f]{40}|[0-9a-f]{64})$/i.test(revision) ? revision : "");
	return commits.some(Boolean) ? commits : [];
}

export function readArgoRecoverySnapshot(client: TauriClient, plan: ArgoRecoveryPlan, cancelScope: string): Promise<RecoverySnapshot> {
	return getRecoverySnapshot(
		client,
		plan.clusterContext,
		plan.target,
		plan.workload,
		plan.kubeconfigEnvVar,
		createFiniteReadRequest(cancelScope, "recovery-snapshot"),
	);
}

export function followedArgoOperation(plan: ArgoRecoveryPlan, snapshot: RecoverySnapshot, submittedAt: string): FollowedOperation {
	const { clusterContext, kubeconfigEnvVar, target, action, intendedRevisions, reviewedSync, label, workload } = plan;
	return {
		clusterContext,
		kubeconfigEnvVar,
		...(label && { label }),
		request: { target, action, snapshot, submittedAt, ...(reviewedSync !== undefined && { reviewedSync }), intendedRevisions, ...(workload && { workload }) },
	};
}

const UNCONFIRMED_KINDS = new Set(["transport", "network", "session", "internal", "serialization", "cancelled"]);

/**
 * Whether a submission that failed with this error kind, or with none, can still have been stored.
 * Any other kind is the backend's or Argo CD's own refusal.
 */
export function argoSubmissionUnconfirmed(kind?: string): boolean {
	return kind === undefined || UNCONFIRMED_KINDS.has(kind);
}
