import type { ManifestEntryRef, ManifestProjectFiles, ManifestSkippedFile } from "@/lib/manifest-projects-types";
import type { PlanInputFile } from "@/lib/plans-types";
import { type PickedFile, projectLimit } from "./project-files";

// The open project outlives the page, so "Change source" on a live object can name its files and a
// draft survives navigation. It stays in memory: manifests can hold Secret values.

export interface OpenProject {
	label: string;
	/** What every preview, comparison and Plan sends. */
	files: readonly PlanInputFile[];
	/** As the last read found it on disk. A file that differs from it is edited. */
	opened: ReadonlyMap<string, string>;
	/** What the user picked, to read it again. */
	picked: readonly PickedFile[];
	skipped: readonly ManifestSkippedFile[];
	entry?: ManifestEntryRef;
}

export interface SourceLocation {
	path: string;
	line?: number;
	/** The user asked to see and edit the values that are likely secret. */
	revealed?: boolean;
}

/** What the last read of the files found, until the next one. */
export type FilesNotice =
	/** `kept` are changed files that also have an edit here. The edit stays. */
	| { state: "changed"; changed: readonly string[]; kept: readonly string[] }
	| { state: "unchanged" }
	| { state: "failed"; message: string };

const contents = (files: readonly PlanInputFile[]): ReadonlyMap<string, string> => new Map(files.map(({ path, content }) => [path, content]));

class ManifestProjectStore {
	project = $state.raw<OpenProject | null>(null);
	/** Edits that no preview has used yet. */
	edits = $state.raw<ReadonlyMap<string, string>>(new Map());
	/** The open file. Every jump is a new value, also to the same line. */
	source = $state.raw<SourceLocation | null>(null);
	defaultNamespace = $state("");
	notice = $state.raw<FilesNotice | null>(null);

	open({ label, files, skipped }: ManifestProjectFiles, picked: readonly PickedFile[]) {
		this.project = { label, files, skipped, picked, opened: contents(files) };
		this.notice = null;
		this.edits = new Map();
		this.source = null;
	}

	close() {
		this.project = null;
		this.notice = null;
		this.edits = new Map();
		this.source = null;
		this.defaultNamespace = "";
	}

	selectEntry(entry: ManifestEntryRef) {
		if (this.project) this.project = { ...this.project, entry };
	}

	has(path: string): boolean {
		return this.project?.opened.has(path) ?? false;
	}

	show(location: SourceLocation | null) {
		// The user already saw the text that they edited.
		this.source = location && this.has(location.path) ? { ...location, revealed: this.changed(location.path) } : null;
	}

	/** Shows the values of the open file. */
	reveal() {
		if (this.source) this.source = { ...this.source, revealed: true };
	}

	/** The text in the editor. */
	text(path: string): string {
		return this.edits.get(path) ?? this.project?.files.find((file) => file.path === path)?.content ?? "";
	}

	changed(path: string): boolean {
		return this.project?.opened.get(path) !== this.text(path);
	}

	get anyChanged(): boolean {
		return this.project?.files.some(({ path }) => this.changed(path)) ?? false;
	}

	edit(path: string, text: string) {
		if (!this.has(path)) return;
		const edits = new Map(this.edits);
		if (text === this.project?.files.find((file) => file.path === path)?.content) edits.delete(path);
		else edits.set(path, text);
		this.edits = edits;
	}

	/** Uses the edits from now on. Returns why they cannot be used. */
	commit(): string | null {
		if (!this.project || this.edits.size === 0) return null;
		const files = this.project.files.map(({ path, content }) => ({ path, content: this.edits.get(path) ?? content }));
		const limit = projectLimit(files);
		if (limit) return limit;
		this.project = { ...this.project, files };
		this.edits = new Map();
		return null;
	}

	/** Takes what is on disk now. An edited file keeps its edit, so no work is lost. Nothing changes when it fails. */
	reread({ label, files: read, skipped }: ManifestProjectFiles, picked: readonly PickedFile[]): FilesNotice {
		const { project } = this;
		if (!project) return { state: "unchanged" };
		const [opened, previewed] = [contents(read), contents(project.files)];
		const changed = [...new Set([...project.opened.keys(), ...opened.keys()])].filter((path) => project.opened.get(path) !== opened.get(path)).sort();
		const kept = changed.filter((path) => project.opened.has(path) && this.changed(path));
		const gone = kept.find((path) => !opened.has(path));
		if (gone) return { state: "failed", message: `${gone} is no longer on disk, but it has an edit here. Discard the edit first.` };
		const files = read.map(({ path, content }) => {
			const mine = previewed.get(path);
			return { path, content: mine !== undefined && mine !== project.opened.get(path) ? mine : content };
		});
		const message = projectLimit(files);
		if (message) return { state: "failed", message };
		// A new value of `project` is previewed again.
		if (changed.length === 0 && picked === project.picked) return { state: "unchanged" };
		this.project = { ...project, label, files, skipped, picked, opened };
		const current = contents(files);
		this.edits = new Map([...this.edits].filter(([path, text]) => current.has(path) && current.get(path) !== text));
		if (this.source && !opened.has(this.source.path)) this.source = null;
		return changed.length > 0 ? { state: "changed", changed, kept } : { state: "unchanged" };
	}

	/** Back to the text on disk. */
	discard(path: string) {
		const opened = this.project?.opened.get(path);
		if (opened !== undefined) this.edit(path, opened);
	}
}

export const manifestProject = new ManifestProjectStore();

// The draft exists nowhere else, so a reload asks first.
globalThis.window?.addEventListener("beforeunload", (event) => {
	if (manifestProject.anyChanged) event.preventDefault();
});
