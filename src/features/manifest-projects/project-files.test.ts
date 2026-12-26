import { describe, expect, test } from "bun:test";
import { MANIFEST_PROJECT_MAX_BYTES, MANIFEST_PROJECT_MAX_FILE_BYTES, MANIFEST_PROJECT_MAX_FILES } from "@/lib/manifest-projects-types";
import { type PickedFile, projectLimit, readPickedProject } from "./project-files";

function file(path: string, content: string | Uint8Array<ArrayBuffer> = "a: 1\n", size?: number): PickedFile {
	const blob = new Blob([content]);
	return { name: path.slice(path.lastIndexOf("/") + 1), webkitRelativePath: path.includes("/") ? path : "", size: size ?? blob.size, arrayBuffer: () => blob.arrayBuffer() };
}

describe("reading a picked project", () => {
	test("a folder keeps paths below its root and lists what it leaves out", async () => {
		const project = await readPickedProject([
			file("shop/base/kustomization.yaml"), file("shop/Kustomization"), file("shop/logo.png"), file("shop/base/app.env"), file("shop/.git/config.yaml"), file("shop/node_modules/a/b.yaml"),
			file("shop/latin.yaml", new Uint8Array([0x61, 0xe9])), file("shop/large.yaml", "", MANIFEST_PROJECT_MAX_FILE_BYTES + 1), file("shop/odd\\name.yaml"),
		]);
		expect(project.label).toBe("shop");
		expect(project.files.map(({ path }) => path)).toEqual(["Kustomization", "base/app.env", "base/kustomization.yaml"]);
		expect(project.skipped.map(({ path }) => path)).toEqual(["large.yaml", "latin.yaml", "logo.png", "odd\\name.yaml"]);
	});

	test("files picked one by one are read whatever their type, and equal names do not replace each other", async () => {
		const project = await readPickedProject([file("values.production"), file("app.yaml", "first"), file("app.yaml", "second")]);
		expect(project.files).toEqual([{ path: "app.yaml", content: "first" }, { path: "values.production", content: "a: 1\n" }]);
		expect(project.skipped.map(({ path }) => path)).toEqual(["app.yaml"]);
	});

	test("a selection over a project limit is refused before a file is read", async () => {
		const unread = (path: string, size: number): PickedFile => ({ ...file(path), size, arrayBuffer: () => { throw new Error("read"); } });
		const many = Array.from({ length: MANIFEST_PROJECT_MAX_FILES + 1 }, (_, index) => unread(`home/${index}.yaml`, 1));
		await expect(readPickedProject(many)).rejects.toThrow("401 readable files");
		const heavy = Array.from({ length: 4 }, (_, index) => unread(`home/${index}.yaml`, MANIFEST_PROJECT_MAX_FILE_BYTES));
		await expect(readPickedProject(heavy)).rejects.toThrow("Open a smaller folder");
	});

	test("the limit counts bytes and paths, as Rust does", () => {
		const third = "é".repeat(MANIFEST_PROJECT_MAX_FILE_BYTES / 2);
		const files = ["a", "b", "c"].map((path) => ({ path, content: third }));
		expect(files.reduce((sum, { content }) => sum + content.length, 0)).toBeLessThan(MANIFEST_PROJECT_MAX_BYTES);
		expect(projectLimit(files)).toContain("larger than 1536 KiB in total");
		expect(projectLimit(files.slice(0, 2))).toBeNull();
	});
});
