import { messageFromError } from "@/lib/error-redaction";
import type { FluxOperationKind, FluxOperationPreview, FluxOperationResult, FluxOperationTarget } from "@/lib/flux-operations-types";
import type { RecoverySnapshot } from "@/lib/recovery-types";
import { executeFluxOperation, getRecoverySnapshot, previewFluxOperation, type TauriClient } from "@/lib/tauri";

// ADR 0039 review of one open Flux object: preview, then a snapshot and one submission. Each completion checks
// that its review is still the current one, so nothing lands on an object the user has left. A
// submission is reported even then, because its request may be stored.

const NOTHING_WRITTEN = "Nothing was written.";
const UNCONFIRMED = "The answer from Kubernetes was lost, so the request may or may not be stored. KubeCove does not send it again. Check the object before you start a new review.";

export interface FluxOperationScope {
	target: FluxOperationTarget;
	workspaceId: string;
	kubeconfigSourceKey?: string;
}

export interface FluxReview {
	operation: FluxOperationKind;
	target: FluxOperationTarget;
	/** `submitting` starts with the snapshot. If that fails, the review is `ready` again. */
	status: "checking" | "ready" | "submitting" | "failed";
	preview: FluxOperationPreview | null;
	/** Why the result cannot be followed. The next submit goes ahead without it. */
	snapshotError: string | null;
	error: string | null;
}

export interface FluxSubmission {
	scope: FluxOperationScope;
	result: FluxOperationResult;
	/** When this client got the answer, or lost it. */
	answeredAt: number;
	/** Absent when the state before the write could not be read. */
	snapshot?: RecoverySnapshot;
	snapshotError: string | null;
}

export interface FluxOperationSessionOptions {
	client: TauriClient;
	/** Called once for each write that was sent, also when the view moved on. */
	onSubmitted: (submission: FluxSubmission) => void;
	/** Rust refused the review or the write. What the object allows may have changed. */
	onRefused: (scope: FluxOperationScope) => void;
	now?: () => Date;
}

interface Run {
	scope: FluxOperationScope;
	view: FluxReview;
}

export type FluxOperationSession = ReturnType<typeof createFluxOperationSession>;

export function createFluxOperationSession({ client, onSubmitted, onRefused, now = () => new Date() }: FluxOperationSessionOptions) {
	const listeners = new Set<(review: FluxReview | null) => void>();
	let scope: FluxOperationScope | null = null;
	let identity = "";
	let run: Run | null = null;

	function publish() {
		for (const listener of listeners) listener(run?.view ?? null);
	}
	function update(current: Run, view: Partial<FluxReview>) {
		current.view = { ...current.view, ...view };
		publish();
	}

	return {
		/** Calls the listener now and after every change. */
		subscribe(listener: (review: FluxReview | null) => void): () => void {
			listeners.add(listener);
			listener(run?.view ?? null);
			return () => void listeners.delete(listener);
		},
		/** Another object, context, workspace or credential source drops the review. */
		retarget(next: FluxOperationScope | null) {
			const nextIdentity = JSON.stringify(next);
			if (nextIdentity === identity) return;
			identity = nextIdentity;
			scope = next;
			run = null;
			publish();
		},
		async review(operation: FluxOperationKind) {
			if (!scope || run?.view.status === "submitting") return;
			const { target, kubeconfigSourceKey } = scope;
			const current: Run = { scope, view: { operation, target, status: "checking", preview: null, snapshotError: null, error: null } };
			run = current;
			publish();
			let preview: FluxOperationPreview;
			try {
				preview = await previewFluxOperation(client, { target, operation, kubeconfigEnvVar: kubeconfigSourceKey });
			} catch (cause) {
				if (run !== current) return;
				onRefused(current.scope);
				update(current, { status: "failed", error: messageFromError(cause) });
				return;
			}
			if (run === current) update(current, { status: "ready", preview });
		},
		async submit() {
			const current = run;
			const preview = current?.view.preview;
			if (!current || !preview || current.view.status !== "ready") return;
			const { snapshotError } = current.view;
			update(current, { status: "submitting" });
			// Read right before the write. A change since the review opened is no result of this operation.
			let snapshot: RecoverySnapshot | undefined;
			if (snapshotError === null) {
				const { target, kubeconfigSourceKey } = current.scope;
				try {
					snapshot = await getRecoverySnapshot(client, target.clusterContext, preview.observation.target, undefined, kubeconfigSourceKey);
				} catch (cause) {
					// The user decides again, now that the result cannot be followed.
					if (run === current) update(current, { status: "ready", snapshotError: messageFromError(cause) });
					return;
				}
			}
			// The user left the reviewed object or workspace before anything was sent.
			if (run !== current) return;
			const sentAt = now().toISOString();
			let result: FluxOperationResult;
			try {
				result = await executeFluxOperation(client, { reviewId: preview.reviewId });
			} catch (cause) {
				const message = messageFromError(cause);
				if (message.startsWith(NOTHING_WRITTEN)) {
					onRefused(current.scope);
					// The review is used up, so only a new one can follow.
					if (run === current) update(current, { status: "failed", error: message });
					return;
				}
				const { target, operation, observation } = preview;
				result = { target, operation, observation, submission: "unconfirmed", message: UNCONFIRMED, submittedAt: sentAt };
			}
			if (run === current) {
				run = null;
				publish();
			}
			onSubmitted({ scope: current.scope, result, answeredAt: now().getTime(), snapshot, snapshotError });
		},
		close() {
			if (!run || run.view.status === "submitting") return;
			run = null;
			publish();
		},
	};
}
