import type {
	ContainerFilesListing,
	ContainerFilesRequest,
	ContainerTransfer,
	ContainerTransferRequest,
	ContainerTransferReview,
} from "./container-files-types";
import { sanitizeKubeconfigRequest } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";

/** Reads one directory level. `unsupportedOperation` means the container lacks the tools for it. */
export async function listContainerFiles(client: TauriClient, request: ContainerFilesRequest): Promise<ContainerFilesListing> {
	return client.invoke<ContainerFilesListing>("list_container_files", { request: sanitizeKubeconfigRequest(request) });
}

/** Reviews one transfer and replaces the pending review. Nothing is copied. */
export async function reviewContainerTransfer(client: TauriClient, request: ContainerTransferRequest): Promise<ContainerTransferReview> {
	return client.invoke<ContainerTransferReview>("review_container_transfer", { request: sanitizeKubeconfigRequest(request) });
}

/** The transfer that a review started. `notFound` until its bytes are requested or sent. */
export async function getContainerTransfer(client: TauriClient, transferId: string): Promise<ContainerTransfer> {
	return client.invoke<ContainerTransfer>("get_container_transfer", { transferId });
}

/** False when the transfer already ended. A cancelled upload removes its partial file. */
export async function cancelContainerTransfer(client: TauriClient, transferId: string): Promise<boolean> {
	return client.invoke<boolean>("cancel_container_transfer", { transferId });
}

const route = (reviewId: string, action: "download" | "upload") => `/api/v1/container-files/${encodeURIComponent(reviewId)}/${action}`;

/**
 * Starts the reviewed download once and resolves when every byte arrived. It rejects on a copy that
 * failed its checksum, was cancelled or was cut off, so a partial file is never saved.
 */
export async function downloadContainerFile(client: TauriClient, reviewId: string, signal?: AbortSignal): Promise<Blob> {
	if (!client.stream) return client.invoke<Blob>("download_container_file", { reviewId });
	return (await client.stream(route(reviewId, "download"), { signal })).blob();
}

/** Sends the reviewed file once. Never call it again for the same review, also after an error. */
export async function uploadContainerFile(client: TauriClient, reviewId: string, file: Blob, signal?: AbortSignal): Promise<ContainerTransfer> {
	if (!client.stream) return client.invoke<ContainerTransfer>("upload_container_file", { reviewId });
	return (await client.stream(route(reviewId, "upload"), { body: file, signal })).json();
}

/**
 * Like `downloadContainerFile`, but writes the bytes to `sink` as they arrive. The sink is closed
 * only when every byte arrived, and aborted on any other end.
 */
export async function saveContainerFile(client: TauriClient, reviewId: string, sink: WritableStream<Uint8Array>, signal: AbortSignal): Promise<void> {
	let body: ReadableStream<Uint8Array> | null;
	try {
		if (!client.stream) throw new Error("This client cannot stream a file.");
		({ body } = await client.stream(route(reviewId, "download"), { signal }));
		if (!body) throw new Error("The server sent no file.");
	} catch (cause) {
		await sink.abort(cause).catch(() => undefined);
		throw cause;
	}
	await body.pipeTo(sink, { signal });
}
