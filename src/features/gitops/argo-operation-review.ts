import type { ArgoManagedResource, ArgoOperationPreflight, ArgoOperationRequest, ArgoRecordedSync } from "@/lib/types";
import { isRecord } from "@/lib/type-guards";

/** What a review states about an operation that acts on something Argo CD recorded or reports. */
export interface ArgoReviewFacts {
	section: "Recorded sync settings" | "Operation to terminate" | "Resource action";
	facts: { label: string; value: string }[];
	note: string;
}

const flag = (value: boolean) => (value ? "Enabled" : "Disabled");

function resourceLabel({ kind, namespace, name }: Pick<ArgoManagedResource, "kind" | "namespace" | "name">): string {
	return `${kind ?? "Resource"} ${namespace ? `${namespace}/` : ""}${name ?? "unknown"}`;
}

function facts(rows: [label: string, value: string | undefined][]): ArgoReviewFacts["facts"] {
	return rows.flatMap(([label, value]) => (value ? [{ label, value }] : []));
}

function recordedSyncFacts(sync: ArgoRecordedSync): ArgoReviewFacts {
	return {
		section: "Recorded sync settings",
		facts: facts([
			["Started", sync.startedAt],
			["Result", sync.phase],
			["Message", sync.message],
			["Started by", sync.initiatedBy],
			["Revision", sync.revision || sync.revisions.join(", ") || "Application target"],
			["Prune", flag(sync.prune)],
			["Dry run", flag(sync.dryRun)],
			["Force", flag(sync.force)],
			["Hooks", sync.skipsHooks ? "Skipped" : undefined],
			["Sync options", sync.syncOptions.join(", ") || "None"],
			["Resources", sync.resources.map(resourceLabel).join(", ") || "All resources"],
		]),
		note: "Argo CD runs the recorded sync again with exactly these settings. Choices under Sync options do not apply.",
	};
}

function resourceActionFacts(request: ArgoOperationRequest): ArgoReviewFacts {
	const parameters = isRecord(request.resourceActionParameters) ? Object.entries(request.resourceActionParameters) : [];
	return {
		section: "Resource action",
		facts: facts([
			["Action", request.resourceAction ?? undefined],
			["Resource", request.resources?.[0] && resourceLabel(request.resources[0])],
			...parameters.map(([name, value]): [string, string] => [name, String(value)]),
		]),
		note: "Argo CD changes the live resource directly. A later sync can overwrite it, so change the Application's source to keep it.",
	};
}

/** Whether the sync will replace, which the Application's own sync options can turn on. */
export function argoReplaceText(review: ArgoOperationPreflight, request: ArgoOperationRequest): string {
	const replaces = review.syncOptions?.includes("Replace=true") === true;
	return replaces && request.replace !== true ? "true (set by the Application)" : String(request.replace);
}

/** Argo CD combines the sync's Replace with a resource's own Force. */
export const REPLACE_WARNING = "Replace is on. Argo CD deletes and recreates every resource whose own sync options include Force=true.";

/** Undefined for operations whose settings the review states in one line. */
export function argoReviewFacts(review: ArgoOperationPreflight): ArgoReviewFacts | undefined {
	if (review.recordedSync) return recordedSyncFacts(review.recordedSync);
	if (review.activeOperation) {
		const { startedAt, phase, revision, initiatedBy } = review.activeOperation;
		return {
			section: "Operation to terminate",
			facts: facts([["Started", startedAt], ["Phase", phase], ["Revision", revision], ["Started by", initiatedBy]]),
			note: "Argo CD stops this operation. Resources it already applied may remain in the cluster.",
		};
	}
	return review.action === "resourceAction" && review.reviewedRequest ? resourceActionFacts(review.reviewedRequest) : undefined;
}

/**
 * Asks for one answer at a time in the detail that started the operation. A review that arrives after
 * the detail closed is declined, so that its operation does not stay locked.
 */
export function createArgoReviewGate(show: (review: ArgoOperationPreflight | null, recoveryError: string | null) => void) {
	let resolve: ((confirmed: boolean) => void) | undefined;
	let closed = false;
	function answer(confirmed = false) {
		resolve?.(confirmed);
		resolve = undefined;
		show(null, null);
	}
	return {
		ask(review: ArgoOperationPreflight, recoveryError: string | null): Promise<boolean> {
			if (closed) return Promise.resolve(false);
			resolve?.(false);
			show(review, recoveryError);
			return new Promise((settle) => {
				resolve = settle;
			});
		},
		answer,
		close() {
			closed = true;
			answer();
		},
	};
}
