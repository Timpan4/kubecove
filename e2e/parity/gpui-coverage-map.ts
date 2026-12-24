// Lists the files the GPUI parity binary compiled, the only GPUI input the coverage map holds.
// Any change to one of them selects the full suite (changed-scenarios.ts), so recording which
// lines each scenario ran would add nothing to a selection.
import { existsSync } from "node:fs";
import { readdir, readFile } from "node:fs/promises";
import { join, relative, resolve, sep } from "node:path";
import { GPUI_CRATE_ROOT } from "./gpui-prebuilt";

/**
 * Repository files listed in cargo dep-info (`*.d`) anywhere under `buildDir`, including
 * `include_*!` inputs. Cargo's build-dir layout keeps each unit's dep-info in
 * `<profile>/build/<package>/<hash>/out/`, so a fixed `deps` directory misses crates. Rustc
 * names workspace members' files relative to the workspace and path dependencies' files
 * absolutely. Units left from earlier builds can add files, which only selects more.
 */
export async function compiledFiles(buildDir: string, workspace: string, root: string): Promise<string[]> {
	const files = new Set<string>();
	const names = existsSync(buildDir) ? await readdir(buildDir, { recursive: true }) : [];
	for (const name of names.filter((entry) => entry.endsWith(".d"))) {
		for (const line of (await readFile(join(buildDir, name), "utf8")).split("\n")) {
			const colon = line.indexOf(": ");
			if (colon < 0) continue;
			for (const path of line.slice(colon + 2).split(/(?<!\\) /).map((part) => part.replaceAll("\\ ", " ").trim()).filter(Boolean)) {
				const repositoryPath = local(root, resolve(workspace, path));
				if (repositoryPath) files.add(repositoryPath);
			}
		}
	}
	if (!files.has(GPUI_CRATE_ROOT)) throw new Error(`Cargo dep-info under ${buildDir} does not list ${GPUI_CRATE_ROOT}, so the coverage map could not tell which Rust files the parity binary compiled`);
	return [...files].sort();
}

/** A repository-relative path, or undefined outside the repository. */
function local(root: string, path: string): string | undefined {
	const relativePath = relative(root, path);
	return relativePath.startsWith("..") || relativePath.startsWith(sep) ? undefined : relativePath.split(sep).join("/");
}
