import { beforeEach, describe, expect, test } from "bun:test";
import { type PickedFile, readPickedProject } from "./project-files";

// Bun loads the rune modules directly, with plain values for their state.
async function load() {
	const previous = Object.getOwnPropertyDescriptor(globalThis, "$state");
	Object.assign(globalThis, { $state: Object.assign(<T>(value: T) => value, { raw: <T>(value: T) => value }) });
	try {
		const { FilesReader } = await import("./files-reader.svelte");
		return { reader: new FilesReader(), ...(await import("./project-store.svelte")) };
	} finally {
		if (previous) Object.defineProperty(globalThis, "$state", previous);
		else Reflect.deleteProperty(globalThis, "$state");
	}
}
const { reader, manifestProject } = await load();

/** A disk that the picked files keep reading, as some browsers do. A missing file fails, as in all of them. */
const disk = new Map<string, string>();
const pick = (): PickedFile[] => [...disk].map(([path, content]) => ({
	name: path, webkitRelativePath: `shop/${path}`, size: content.length,
	arrayBuffer: () => {
		const now = disk.get(path);
		return now === undefined ? Promise.reject(new Error("NotFoundError")) : new Blob([now]).arrayBuffer();
	},
}));
const text = (path: string) => manifestProject.project?.files.find((file) => file.path === path)?.content;

beforeEach(async () => {
	disk.clear();
	for (const path of ["a.yaml", "b.yaml", "c.yaml"]) disk.set(path, "1");
	const picked = pick();
	manifestProject.open(await readPickedProject(picked), picked);
});

describe("reading the files again", () => {
	test("only unchanged files lead to a review", async () => {
		expect(await reader.read()).toBe(true);
		expect(manifestProject.notice).toBeNull();
		disk.set("b.yaml", "2");
		expect(await reader.read()).toBe(false);
		expect(manifestProject.notice).toEqual({ state: "changed", changed: ["b.yaml"], kept: [] });
		expect(text("b.yaml")).toBe("2");
		// The new files are the preview now.
		expect(await reader.read()).toBe(true);
	});

	test("a file that cannot be read keeps the preview and names the file", async () => {
		disk.set("a.yaml", "2");
		disk.delete("b.yaml");
		expect(await reader.read()).toBe(false);
		expect(manifestProject.notice).toMatchObject({ state: "failed", message: expect.stringContaining("b.yaml") });
		expect(text("a.yaml")).toBe("1");
	});

	test("an edit is kept, and never lost with its file", async () => {
		manifestProject.edit("a.yaml", "mine");
		manifestProject.commit();
		manifestProject.edit("b.yaml", "pending");
		disk.set("a.yaml", "disk").set("c.yaml", "disk");
		await reader.reload(pick());
		expect(manifestProject.notice).toEqual({ state: "changed", changed: ["a.yaml", "c.yaml"], kept: ["a.yaml"] });
		expect(["a.yaml", "b.yaml", "c.yaml"].map(text)).toEqual(["mine", "1", "disk"]);
		expect(manifestProject.text("b.yaml")).toBe("pending");

		disk.delete("a.yaml");
		await reader.reload(pick());
		expect(manifestProject.notice).toMatchObject({ state: "failed", message: expect.stringContaining("a.yaml is no longer on disk") });
		manifestProject.discard("a.yaml");
		expect(manifestProject.text("a.yaml")).toBe("disk");
	});

	test("an answer for a page or project that is gone is dropped", async () => {
		const left = reader.read();
		reader.stop();
		expect(await left).toBe(false);
		const closed = reader.read();
		manifestProject.close();
		expect(await closed).toBe(false);
		expect(manifestProject.notice).toBeNull();
		expect(reader.reading).toBe(false);
	});
});

test("an edited file shows its text, and every other file hides its values again", () => {
	manifestProject.show({ path: "a.yaml" });
	manifestProject.reveal();
	expect(manifestProject.source?.revealed).toBe(true);
	manifestProject.show({ path: "a.yaml", line: 1 });
	expect(manifestProject.source?.revealed).toBe(false);
	manifestProject.edit("a.yaml", "mine");
	manifestProject.show({ path: "a.yaml" });
	expect(manifestProject.source?.revealed).toBe(true);
});
