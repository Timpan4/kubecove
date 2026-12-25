import { downloadContainerFile, saveContainerFile, type TauriClient } from "@/lib/tauri";

/** Where the bytes of a confirmed download go. */
export interface DownloadDestination {
	/** Resolves when the whole file is saved. A copy that ends early is never saved. */
	receive(reviewId: string, signal: AbortSignal): Promise<void>;
	/** Undoes the choice when nothing was started. */
	discard(): Promise<void>;
}

// Chromium only, and only over HTTPS or on localhost, so TypeScript's DOM types leave the picker out.
interface PickedFile {
	createWritable(): Promise<WritableStream<Uint8Array>>;
	getFile(): Promise<File>;
	remove?(): Promise<void>;
}
interface FilePicker {
	showSaveFilePicker?: (options: { suggestedName: string }) => Promise<PickedFile>;
}
declare global {
	var showSaveFilePicker: FilePicker["showSaveFilePicker"];
}

/** Whether a download goes straight to the picked file instead of through the browser's own storage. */
export const streamsToDisk = (client: TauriClient, host: FilePicker = globalThis) => Boolean(client.stream && host.showSaveFilePicker);

function save(blob: Blob, fileName: string) {
	const url = URL.createObjectURL(blob);
	const link = document.createElement("a");
	link.href = url;
	link.download = fileName;
	link.click();
	setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

/** Asks where to save, or uses the browser's download folder where it cannot ask. Null when the user dismissed it. */
export async function pickDownloadDestination(client: TauriClient, fileName: string, host: FilePicker = globalThis): Promise<DownloadDestination | null> {
	if (streamsToDisk(client, host)) {
		try {
			const picked = await host.showSaveFilePicker?.({ suggestedName: fileName });
			if (picked) return pickedDestination(client, picked);
		} catch (cause) {
			if (cause instanceof DOMException && cause.name === "AbortError") return null;
			// A policy can forbid the picker. The browser's own download still works.
		}
	}
	return {
		receive: async (reviewId, signal) => {
			const blob = await downloadContainerFile(client, reviewId, signal);
			signal.throwIfAborted();
			save(blob, fileName);
		},
		discard: async () => undefined,
	};
}

function pickedDestination(client: TauriClient, picked: PickedFile): DownloadDestination {
	/** The picker creates an empty file at once. A file with content is the user's, and an aborted write leaves it as it was. */
	async function discard() {
		try {
			if ((await picked.getFile()).size === 0) await picked.remove?.();
		} catch {
			// The empty file stays.
		}
	}
	return {
		receive: async (reviewId, signal) => {
			try {
				await saveContainerFile(client, reviewId, await picked.createWritable(), signal);
			} catch (cause) {
				await discard();
				throw cause;
			}
		},
		discard,
	};
}
