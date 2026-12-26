import { expect, test } from "bun:test";
import type { TauriClient } from "@/lib/tauri";
import { pickDownloadDestination } from "./download-destination";

/** A server whose copy ends with `end`, and a picker whose file holds `before` until a write is closed. */
function setup(end: "complete" | "broken" | "refused", before = "") {
	const file = { content: before, removed: false };
	const client: TauriClient = {
		invoke: () => Promise.reject(new Error("unused")),
		stream: async () => {
			if (end === "refused") throw new Error("Nothing was copied.");
			let sent = false;
			return new Response(new ReadableStream({
				pull(controller) {
					if (!sent) controller.enqueue(new TextEncoder().encode("part"));
					else if (end === "complete") controller.close();
					else controller.error(new Error("cut off"));
					sent = true;
				},
			}));
		},
	};
	const picker = {
		showSaveFilePicker: async () => ({
			getFile: async () => new File([file.content], "server.log"),
			remove: async () => { file.removed = true; },
			createWritable: async () => {
				let written = "";
				return new WritableStream<Uint8Array>({
					write: (chunk) => { written += new TextDecoder().decode(chunk); },
					close: () => { file.content = written; },
				});
			},
		}),
	};
	return { file, client, picker };
}
const receive = async ({ client, picker }: ReturnType<typeof setup>) =>
	(await pickDownloadDestination(client, "server.log", picker))?.receive("review", new AbortController().signal);

test("the picked file changes only when every byte arrived", async () => {
	const complete = setup("complete", "old");
	await receive(complete);
	expect(complete.file).toEqual({ content: "part", removed: false });
	for (const end of ["broken", "refused"] as const) {
		const kept = setup(end, "old");
		await expect(receive(kept)).rejects.toThrow();
		expect(kept.file).toEqual({ content: "old", removed: false });
		const created = setup(end);
		await expect(receive(created)).rejects.toThrow();
		expect(created.file.removed).toBe(true);
	}
});

test("a dismissed picker is no destination, and a forbidden one falls back to a download", async () => {
	const { client } = setup("complete");
	const failing = (name: string) => ({ showSaveFilePicker: () => Promise.reject(new DOMException("", name)) });
	expect(await pickDownloadDestination(client, "server.log", failing("AbortError"))).toBeNull();
	expect(await pickDownloadDestination(client, "server.log", failing("SecurityError"))).not.toBeNull();
});
