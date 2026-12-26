import type { DebugContainerPreview, DebugContainerRequest, DebugContainerResult } from "@/lib/debug-containers-types";
import { messageFromError } from "@/lib/error-redaction";
import { executeDebugContainer, previewDebugContainer } from "@/lib/tauri-debug-containers";
import type { TauriClient } from "@/lib/tauri";

// ADR 0048 review of one debug container: a preview, then one submission. Each completion checks
// that its review is still the current one, so nothing lands on a Pod the user has left. A
// submission is reported even then, because the container may be in the Pod for good.

const NOTHING_WRITTEN = "Nothing was written.";
const UNCONFIRMED = "The answer from Kubernetes was lost, so the container may or may not be in the Pod. KubeCove does not send it again. Check the Pod before you start a new review.";

export interface DebugReview {
	request: DebugContainerRequest;
	status: "checking" | "ready" | "submitting" | "failed";
	preview: DebugContainerPreview | null;
	error: string | null;
}

export interface DebugContainerSessionOptions {
	client: TauriClient;
	/** Called once for each write that was sent, also when the view moved on. */
	onSubmitted: (request: DebugContainerRequest, result: DebugContainerResult) => void;
	/** Rust refused the review or the write. What the Pod allows may have changed. */
	onRefused: () => void;
	now?: () => Date;
}

export function createDebugContainerSession({ client, onSubmitted, onRefused, now = () => new Date() }: DebugContainerSessionOptions) {
	const listeners = new Set<(review: DebugReview | null) => void>();
	let run: { view: DebugReview } | null = null;

	function publish() {
		for (const listener of listeners) listener(run?.view ?? null);
	}
	function update(current: { view: DebugReview }, view: Partial<DebugReview>) {
		// A review that was left behind has nobody to tell.
		if (run !== current) return;
		current.view = { ...current.view, ...view };
		publish();
	}

	return {
		/** Calls the listener now and after every change. */
		subscribe(listener: (review: DebugReview | null) => void): () => void {
			listeners.add(listener);
			listener(run?.view ?? null);
			return () => void listeners.delete(listener);
		},
		async review(request: DebugContainerRequest) {
			if (run?.view.status === "submitting") return;
			const view: DebugReview = { request, status: "checking", preview: null, error: null };
			const current = { view };
			run = current;
			publish();
			try {
				update(current, { status: "ready", preview: await previewDebugContainer(client, request) });
			} catch (cause) {
				update(current, { status: "failed", error: messageFromError(cause) });
				if (run === current) onRefused();
			}
		},
		async submit() {
			const current = run;
			const preview = current?.view.preview;
			if (!current || !preview || current.view.status !== "ready") return;
			update(current, { status: "submitting" });
			const sentAt = now().toISOString();
			let result: DebugContainerResult;
			try {
				result = await executeDebugContainer(client, { reviewId: preview.reviewId });
			} catch (cause) {
				const message = messageFromError(cause);
				if (message.startsWith(NOTHING_WRITTEN)) {
					// The review is used up, so only a new one can follow.
					update(current, { status: "failed", error: message });
					onRefused();
					return;
				}
				// Any other failure does not say whether Kubernetes stored the container.
				result = { target: preview.target, container: preview.container, submission: "unconfirmed", message: UNCONFIRMED, submittedAt: sentAt };
			}
			if (run === current) {
				run = null;
				publish();
			}
			onSubmitted(current.view.request, result);
		},
		/** Drops the review. A request that is being sent keeps it, because its answer still matters. */
		close() {
			if (!run || run.view.status === "submitting") return;
			run = null;
			publish();
		},
		/** The Pod is no longer on screen. */
		leave() {
			run = null;
			publish();
		},
	};
}
