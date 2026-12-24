import { isRecord } from "@/lib/type-guards";
import type {
	ArgoApplicationInspector,
	ArgoOperationAction,
	JsonValue,
} from "@/lib/types";
import { messageFromError } from "@/lib/error-redaction";

export function argoValue(
	value: JsonValue | undefined,
	...path: string[]
): JsonValue | undefined {
	let current = value;
	for (const key of path) {
		if (!isRecord(current)) return undefined;
		current = current[key];
	}
	return current;
}

export function argoText(
	value: JsonValue | undefined,
	...path: string[]
): string | null {
	const result = argoValue(value, ...path);
	return String(result) === result ? result : null;
}

export function argoOperationProgress(inspector: ArgoApplicationInspector) {
	const state = inspector.operationState;
	const reported = argoText(state, "phase");
	const phase =
		inspector.operationRequested &&
		!["Running", "Terminating"].includes(reported ?? "")
			? "Pending"
			: reported;
	const resources = argoValue(state, "syncResult", "resources");
	return {
		phase,
		message: messageFromError(argoText(state, "message") ?? ""),
		active:
			inspector.operationRequested === true ||
			phase === "Running" ||
			phase === "Terminating",
		refreshing: Boolean(inspector.refreshRequested),
		resources: (Array.isArray(resources) ? resources : []).map((resource) => ({
			kind: argoText(resource, "kind") ?? "Resource",
			name: argoText(resource, "name") ?? "Unknown",
			namespace: argoText(resource, "namespace"),
			phase:
				argoText(resource, "hookPhase") ??
				argoText(resource, "status") ??
				"Unknown",
			message: messageFromError(argoText(resource, "message") ?? ""),
		})),
	};
}

export function argoObservation(inspector: ArgoApplicationInspector) {
	return {
		uid: inspector.application.uid,
		reconciledAt: argoText(inspector.status, "reconciledAt"),
		operation: argoText(inspector.operationState, "startedAt"),
	};
}

/**
 * Whether Argo CD shows any sign of an operation whose submission got no answer. A new sync can be
 * someone else's, so this alone never confirms one.
 */
export function argoOperationArrived(
	action: ArgoOperationAction,
	baseline: ReturnType<typeof argoObservation>,
	inspector: ArgoApplicationInspector,
): boolean {
	const current = argoObservation(inspector);
	const progress = argoOperationProgress(inspector);
	switch (action) {
		case "refresh":
		case "hardRefresh":
			return progress.refreshing || current.reconciledAt !== baseline.reconciledAt;
		case "terminate":
			return progress.phase !== "Running" || current.operation !== baseline.operation;
		// Argo CD records no operation for a resource action.
		case "resourceAction":
			return false;
		default:
			return progress.active || current.operation !== baseline.operation;
	}
}

export function argoOperationOutcome(
	action: ArgoOperationAction,
	baseline: ReturnType<typeof argoObservation>,
	inspector: ArgoApplicationInspector,
	sawPending: boolean,
): "pending" | "succeeded" | "failed" {
	const current = argoObservation(inspector);
	if (action === "refresh" || action === "hardRefresh") {
		if (inspector.refreshRequested) return "pending";
		return sawPending ||
			(current.reconciledAt !== null &&
				current.reconciledAt !== baseline.reconciledAt)
			? "succeeded"
			: "pending";
	}
	const progress = argoOperationProgress(inspector);
	// The operation it ends was there before, and ends as Failed when that worked.
	if (action === "terminate") return progress.active && current.operation === baseline.operation ? "pending" : "succeeded";
	if (
		progress.active ||
		(!sawPending && current.operation === baseline.operation)
	)
		return "pending";
	if (progress.phase === "Succeeded") return "succeeded";
	if (progress.phase === "Failed" || progress.phase === "Error")
		return "failed";
	return "pending";
}

/** How a termination ended. The operation can also finish, or make way for a later one, on its own. */
export function argoTerminationResult(baseline: ReturnType<typeof argoObservation>, inspector: ArgoApplicationInspector): string {
	const finished = argoOperationProgress(inspector).phase === "Succeeded" && argoObservation(inspector).operation === baseline.operation;
	return finished
		? "The operation succeeded before it was terminated, so what it applied remains."
		: "Argo CD ended the operation. Resources it already applied may remain.";
}
