import { expect, test } from "bun:test";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { compiledFiles } from "./gpui-coverage-map";

// Failure modes: a crate's dep-info in a nested unit directory is missed, a file outside the
// repository enters the map, or an empty inventory lets compiled Rust changes select nothing.
test("lists the repository files in every unit's dep-info and rejects an inventory without the GPUI crate", async () => {
	await mkdir("e2e/artifacts", { recursive: true });
	const root = await mkdtemp(resolve("e2e/artifacts/compiled-files-test-"));
	const workspace = join(root, "rust", "gpui");
	const build = join(workspace, "build");
	const unit = async (name: string, inputs: string[]) => {
		const directory = join(build, "debug", "build", name, "hash", "out");
		await mkdir(directory, { recursive: true });
		await writeFile(join(directory, `${name}.d`), `${join(directory, name)}: ${inputs.join(" ")}\n`);
	};
	try {
		await unit("kubecove", [join(root, "rust", "src", "lib.rs"), join(root, "src", "lib", "with\\ space.json"), "/outside/registry/lib.rs"]);
		await expect(compiledFiles(build, workspace, root)).rejects.toThrow("rust/gpui/src/lib.rs");
		await unit("kubecove-gpui", ["src/lib.rs", "src/page.rs"]);
		expect(await compiledFiles(build, workspace, root)).toEqual([
			"rust/gpui/src/lib.rs", "rust/gpui/src/page.rs", "rust/src/lib.rs", "src/lib/with space.json",
		]);
	} finally {
		await rm(root, { recursive: true, force: true });
	}
});
