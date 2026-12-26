import { containerUploadSource } from "@/lib/container-upload-source";
import {
	type ContainerFileTarget,
	type ContainerTransfer,
	type ContainerTransferDirection,
	type ContainerTransferRequest,
	type ContainerTransferReview,
	MAX_CONTAINER_TRANSFER_BYTES,
} from "@/lib/container-files-types";
import { messageFromError } from "@/lib/error-redaction";
import {
	cancelContainerTransfer,
	getContainerTransfer,
	isAppError,
	reviewContainerTransfer,
	type TauriClient,
	uploadContainerFile,
} from "@/lib/tauri";
import { childPath, formatSize, isRunning, parentPath, type TransferProgress } from "./container-files-model";
import type { DownloadDestination } from "./download-destination";

// One reviewed transfer at a time (ADR 0049). The byte stream says when a copy ended, and
// `get_container_transfer` says how. A review is used once, so nothing here ever starts a copy again.

const POLL_MS = 500;
/** Failed reads in a row before a transfer whose stream broke counts as lost. */
const LOST_READS = 5;

/** The container that a listing was read from, and the source it was read with. */
export interface TransferScope {
	target: ContainerFileTarget;
	kubeconfigEnvVar?: string;
}

export interface TransferReviewView {
	scope: TransferScope;
	direction: ContainerTransferDirection;
	path: string;
	fileName: string;
	/** `starting` lasts while the user picks where a download goes. */
	status: "hashing" | "checking" | "ready" | "starting" | "failed";
	/** Kept while a changed overwrite choice is reviewed again. */
	review: ContainerTransferReview | null;
	overwrite: boolean;
	error: string | null;
}

export interface TransferView extends TransferProgress {
	scope: TransferScope;
	direction: ContainerTransferDirection;
	path: string;
	/** The verification of a completed copy, or the reason of any other end. */
	detail: string | null;
	warnings: readonly string[];
	/** A cancel was asked for and the copy has not ended yet. */
	stopping: boolean;
}

export interface TransferSessionState {
	review: TransferReviewView | null;
	transfer: TransferView | null;
}

export interface TransferSessionOptions {
	client: TauriClient;
	/** Null when the user dismissed the choice. */
	pickDestination: (fileName: string) => Promise<DownloadDestination | null>;
	/** An upload put its file in place in this directory. */
	onUploaded: (scope: TransferScope, directory: string) => void;
	wait?: (ms: number) => Promise<void>;
}

interface Review {
	view: TransferReviewView;
	file?: File;
	source?: ContainerTransferRequest["source"];
	abort: AbortController;
}
interface Run {
	id: string;
	view: TransferView;
	abort: AbortController;
	ended: boolean;
	/** Why the copy was stopped here. An empty reason is the user's own cancel. */
	stopReason: string | null;
}

export type ContainerTransferSession = ReturnType<typeof createContainerTransferSession>;

export function createContainerTransferSession({
	client,
	pickDestination,
	onUploaded,
	wait = (ms) => new Promise((resolve) => { setTimeout(resolve, ms); }),
}: TransferSessionOptions) {
	const listeners = new Set<(state: TransferSessionState) => void>();
	let review: Review | null = null;
	let run: Run | null = null;

	const state = (): TransferSessionState => ({ review: review?.view ?? null, transfer: run?.view ?? null });
	function publish() {
		for (const listener of listeners) listener(state());
	}
	function updateReview(current: Review, view: Partial<TransferReviewView>) {
		current.view = { ...current.view, ...view };
		if (review === current) publish();
	}
	function updateRun(current: Run, view: Partial<TransferView>) {
		current.view = { ...current.view, ...view };
		if (run === current) publish();
	}

	async function check(current: Review, overwrite: boolean) {
		const { scope, direction, path } = current.view;
		updateReview(current, { status: "checking", overwrite, error: null });
		try {
			const answer = await reviewContainerTransfer(client, { ...scope, direction, path, ...(current.source && { source: current.source, overwrite }) });
			updateReview(current, { status: "ready", review: answer, path: answer.path, fileName: answer.fileName });
		} catch (cause) {
			// The refused review replaced the earlier one, so that can no longer be confirmed.
			updateReview(current, { status: "failed", review: null, error: messageFromError(cause) });
		}
	}

	function open(scope: TransferScope, direction: ContainerTransferDirection, path: string, fileName: string, file?: File): Review | null {
		if (review?.view.status === "starting" || (run && !run.ended)) return null;
		review?.abort.abort();
		review = {
			view: { scope, direction, path, fileName, status: file ? "hashing" : "checking", review: null, overwrite: false, error: null },
			file,
			abort: new AbortController(),
		};
		publish();
		return review;
	}

	function finish(current: Run, view: Partial<TransferView>) {
		if (current.ended) return;
		current.ended = true;
		updateRun(current, { warnings: [], ...view, stopping: false });
		if (view.state === "completed" && current.view.direction === "upload") onUploaded(current.view.scope, parentPath(current.view.path));
	}
	function finishWith(current: Run, transfer: ContainerTransfer) {
		const { state, transferredBytes, totalBytes, verification, failure, warnings } = transfer;
		const stopped = state === "cancelled" ? current.stopReason : null;
		finish(current, { state, transferredBytes, totalBytes, warnings, verified: verification?.verified ?? false, detail: verification?.message ?? failure?.message ?? (stopped || null) });
	}

	/** Shows how far the copy is until its stream ends. */
	async function follow(current: Run) {
		for (;;) {
			await wait(POLL_MS);
			if (current.ended) return;
			try {
				const read = await getContainerTransfer(client, current.id);
				if (current.ended) return;
				// The end is reported once the stream has ended too, because the last bytes can still be on their way.
				if (isRunning(read)) updateRun(current, { state: read.state, transferredBytes: read.transferredBytes, totalBytes: read.totalBytes });
			} catch {
				// Not started yet, or a lost answer. The stream decides.
			}
		}
	}

	/** Reads how a copy ended after its stream did. `broken` is the error that ended the stream. */
	async function settle(current: Run, broken: { message: string } | null) {
		const { direction, path } = current.view;
		const upload = direction === "upload";
		for (let failed = 0; ;) {
			let read: ContainerTransfer;
			try {
				read = await getContainerTransfer(client, current.id);
				failed = 0;
			} catch (cause) {
				if (isAppError(cause) && cause.kind === "notFound") {
					if (current.stopReason !== null) return finish(current, { state: "cancelled", detail: current.stopReason || null });
					if (broken) return finish(current, { state: "failed", detail: broken.message });
				} else if (++failed < LOST_READS) {
					await wait(POLL_MS);
					continue;
				}
				if (!broken) return finish(current, { state: "completed", detail: "Not verified: the result of the checksum could not be read." });
				return finish(current, upload
					? { state: "unconfirmed", detail: `The connection to KubeCove ended, so ${path} may or may not be there. KubeCove does not send it again. Check the directory first.` }
					: { state: "failed", detail: `${broken.message} The file was not saved.` });
			}
			if (broken && !upload && (read.state === "completed" || isRunning(read))) {
				if (isRunning(read)) await cancelContainerTransfer(client, current.id).catch(() => false);
				return finish(current, current.stopReason === null
					? { state: "failed", detail: `The copy did not arrive complete, so it was not saved. ${broken.message}` }
					: { state: "cancelled", detail: current.stopReason || null });
			}
			if (!isRunning(read)) return finishWith(current, read);
			updateRun(current, { state: read.state, transferredBytes: read.transferredBytes, totalBytes: read.totalBytes });
			await wait(POLL_MS);
		}
	}

	async function copy(current: Run, start: (signal: AbortSignal) => Promise<ContainerTransfer | undefined>) {
		void follow(current);
		try {
			const transfer = await start(current.abort.signal);
			if (transfer && !isRunning(transfer)) return finishWith(current, transfer);
		} catch (cause) {
			return settle(current, { message: messageFromError(cause) });
		}
		return settle(current, null);
	}

	/** Stops the copy. Rust removes the partial file of an upload. */
	async function stop(reason: string) {
		const current = run;
		if (!current || current.ended || current.stopReason !== null) return;
		current.stopReason = reason;
		updateRun(current, { stopping: true });
		const stopped = await cancelContainerTransfer(client, current.id).catch(() => false);
		// Without its answer the server learns it from the closed stream. An accepted upload cancel still sends its answer.
		if (!stopped || current.view.direction === "download") current.abort.abort();
	}
	function close() {
		if (!review || review.view.status === "starting") return;
		review.abort.abort();
		review = null;
		publish();
	}

	return {
		/** Calls the listener now and after every change. */
		subscribe(listener: (state: TransferSessionState) => void): () => void {
			listeners.add(listener);
			listener(state());
			return () => void listeners.delete(listener);
		},
		async reviewDownload(scope: TransferScope, path: string, fileName: string) {
			const current = open(scope, "download", path, fileName);
			if (current) await check(current, false);
		},
		async reviewUpload(scope: TransferScope, directory: string, file: File) {
			const current = open(scope, "upload", childPath(directory, file.name), file.name, file);
			if (!current) return;
			if (file.size > MAX_CONTAINER_TRANSFER_BYTES) {
				// Rust refuses it as well. This saves reading the whole file first.
				updateReview(current, { status: "failed", error: `${file.name} is larger than the ${formatSize(MAX_CONTAINER_TRANSFER_BYTES)} limit.` });
				return;
			}
			try {
				current.source = await containerUploadSource(file, current.abort.signal);
			} catch (cause) {
				updateReview(current, { status: "failed", error: `${file.name} could not be read. ${messageFromError(cause)}` });
				return;
			}
			if (review === current) await check(current, false);
		},
		/** Another choice needs another review, because Rust binds it. */
		async setOverwrite(overwrite: boolean) {
			if (review?.view.status === "ready") await check(review, overwrite);
		},
		async confirm() {
			const current = review;
			const id = current?.view.review?.reviewId;
			if (!current || !id || current.view.status !== "ready") return;
			const { scope, direction, path, fileName } = current.view;
			const { file } = current;
			let destination: DownloadDestination | null = null;
			if (direction === "download") {
				updateReview(current, { status: "starting" });
				destination = await pickDestination(fileName);
				if (review !== current) return destination?.discard();
				// Nothing was started, so the review is still good.
				if (!destination) return updateReview(current, { status: "ready" });
			}
			const started: Run = {
				id,
				view: {
					scope, direction, path, state: "copying", transferredBytes: 0, totalBytes: current.view.review?.size,
					detail: null, warnings: [], stopping: false,
				},
				abort: new AbortController(),
				ended: false,
				stopReason: null,
			};
			review = null;
			run = started;
			publish();
			await copy(started, async (signal) => {
				if (file) return uploadContainerFile(client, id, file, signal);
				await destination?.receive(id, signal);
				return undefined;
			});
		},
		close,
		cancel: () => stop(""),
		/** The Pod is gone from this view. No review and no copy may outlive it. */
		leave(reason: string) {
			review?.abort.abort();
			review = null;
			publish();
			void stop(reason);
		},
	};
}
