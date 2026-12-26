import { MANIFEST_PROJECT_MAX_BYTES, MANIFEST_PROJECT_MAX_FILE_BYTES, MANIFEST_PROJECT_MAX_FILES, type ManifestProjectFiles, type ManifestSkippedFile } from "@/lib/manifest-projects-types";
import type { PlanInputFile } from "@/lib/plans-types";

// Reads what the user picked into the bytes that Rust accepts. Rust checks the same limits again,
// and `manifest_projects/reader.rs` leaves out the same files for the desktop.

const EXTENSIONS = [".yaml", ".yml", ".json", ".tpl", ".env", ".properties", ".conf", ".txt"];

/** The part of a browser `File` that the reader uses. */
export type PickedFile = Pick<File, "name" | "size" | "arrayBuffer" | "webkitRelativePath">;

/** Why a selection cannot be used. The message is for the user. */
export class SelectionError extends Error {}

const UNREADABLE = "The browser could not read this file.";

const kib = (bytes: number) => `${Math.floor(bytes / 1024)} KiB`;
const encodedLength = (text: string) => new TextEncoder().encode(text).length;

/** The path below the picked folder, whose own name is the first segment. */
function relativePath({ name, webkitRelativePath }: PickedFile): string {
	return webkitRelativePath ? webkitRelativePath.slice(webkitRelativePath.indexOf("/") + 1) : name;
}

function readable(path: string): boolean {
	const name = path.slice(path.lastIndexOf("/") + 1);
	return name === "Kustomization" || EXTENSIONS.some((extension) => name.toLowerCase().endsWith(extension));
}

/** Git data and tool caches, which the desktop reader also leaves out without a word. */
function ignored(path: string): boolean {
	return path.split("/").some((segment) => segment.startsWith(".") || segment === "node_modules");
}

/** The paths that Rust accepts. One other path would refuse the whole project. */
function acceptedPath(path: string): boolean {
	return encodedLength(path) <= 1024 && !/^[a-z]:/i.test(path) && !/[\\\0\n\r]/.test(path)
		&& path.split("/").every((segment) => segment !== "" && segment !== "." && segment !== "..");
}

/** Why these files are too many or too large together, or null. */
export function projectLimit(files: readonly PlanInputFile[]): string | null {
	if (files.length > MANIFEST_PROJECT_MAX_FILES) return `This project has ${files.length} readable files. KubeCove opens at most ${MANIFEST_PROJECT_MAX_FILES}.`;
	let total = 0;
	for (const { path, content } of files) {
		const size = encodedLength(content);
		if (size > MANIFEST_PROJECT_MAX_FILE_BYTES) return `${path} is larger than ${kib(MANIFEST_PROJECT_MAX_FILE_BYTES)}.`;
		total += size + encodedLength(path);
	}
	return total > MANIFEST_PROJECT_MAX_BYTES ? `This project is larger than ${kib(MANIFEST_PROJECT_MAX_BYTES)} in total.` : null;
}

/** Names a few files and counts the rest. */
export function nameFiles(paths: readonly string[]): string {
	const named = paths.slice(0, 3).join(", ");
	return paths.length > 3 ? `${named} and ${paths.length - 3} more` : named;
}

/**
 * Reads a selection again for the open project. A browser refuses a file that changed on disk after
 * it was picked, and that must not look like a file that was left out.
 */
export async function rereadProject(picked: readonly PickedFile[], known: ReadonlyMap<string, string>): Promise<ManifestProjectFiles> {
	const read = await readPickedProject(picked);
	const lost = read.skipped.filter(({ path, reason }) => reason === UNREADABLE && known.has(path)).map(({ path }) => path);
	if (lost.length > 0) throw new SelectionError(`${nameFiles(lost)} changed on disk or cannot be read any more. Press Reload files and choose the project again.`);
	if (read.files.length === 0) throw new SelectionError("This selection has no file that KubeCove reads.");
	return read;
}

/** Reads a picked folder, or files picked one by one. Refuses the whole selection when it is over a project limit. */
export async function readPickedProject(picked: readonly PickedFile[]): Promise<ManifestProjectFiles> {
	const skipped: ManifestSkippedFile[] = [];
	const chosen: { path: string; file: PickedFile }[] = [];
	const paths = new Set<string>();
	const folder = picked[0]?.webkitRelativePath.split("/", 1)[0];
	for (const file of picked) {
		const path = relativePath(file);
		if (folder && ignored(path)) continue;
		if (folder && !readable(path)) skipped.push({ path, reason: "Only configuration text files are read." });
		else if (!acceptedPath(path)) skipped.push({ path, reason: "KubeCove cannot use this path." });
		else if (paths.has(path)) skipped.push({ path, reason: "Another file has the same name. Open the folder instead." });
		else if (file.size > MANIFEST_PROJECT_MAX_FILE_BYTES) skipped.push({ path, reason: `Larger than ${kib(MANIFEST_PROJECT_MAX_FILE_BYTES)}.` });
		else {
			paths.add(path);
			chosen.push({ path, file });
		}
	}
	// Before any read, so a home directory picked by mistake is not loaded.
	const size = chosen.reduce((sum, { file }) => sum + file.size, 0);
	if (chosen.length > MANIFEST_PROJECT_MAX_FILES) throw new SelectionError(`This selection has ${chosen.length} readable files. KubeCove opens at most ${MANIFEST_PROJECT_MAX_FILES}. Open a smaller folder.`);
	if (size > MANIFEST_PROJECT_MAX_BYTES) throw new SelectionError(`This selection has ${kib(size)} of readable files. KubeCove opens at most ${kib(MANIFEST_PROJECT_MAX_BYTES)}. Open a smaller folder.`);
	const files: PlanInputFile[] = [];
	await Promise.all(chosen.map(async ({ path, file }) => {
		let bytes: ArrayBuffer;
		try {
			bytes = await file.arrayBuffer();
		} catch {
			skipped.push({ path, reason: UNREADABLE });
			return;
		}
		try {
			files.push({ path, content: new TextDecoder("utf-8", { fatal: true }).decode(bytes) });
		} catch {
			skipped.push({ path, reason: "Not UTF-8 text." });
		}
	}));
	const byPath = (a: { path: string }, b: { path: string }) => (a.path < b.path ? -1 : 1);
	files.sort(byPath);
	const limit = projectLimit(files);
	if (limit) throw new SelectionError(limit);
	return { label: folder || (picked.length === 1 && picked[0] ? picked[0].name : `${picked.length} files`), files, skipped: skipped.sort(byPath) };
}
