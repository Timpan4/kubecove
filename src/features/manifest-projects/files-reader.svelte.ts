import { type PickedFile, rereadProject, SelectionError } from "./project-files";
import { manifestProject } from "./project-store.svelte";

/** Reads the files of the open project again, one read at a time. What it found is `manifestProject.notice`. */
export class FilesReader {
	reading = $state(false);
	private current = 0;

	/** Returns whether the files are still the previewed ones, so only that may lead to a review. */
	async read(picked = manifestProject.project?.picked): Promise<boolean> {
		const opened = manifestProject.project?.opened;
		if (!opened || !picked) return false;
		this.current += 1;
		const mine = this.current;
		// The user can leave, close the project or open another one while the files are read.
		const stale = () => mine !== this.current || manifestProject.project?.opened !== opened;
		this.reading = true;
		manifestProject.notice = null;
		try {
			const read = await rereadProject(picked, opened);
			if (stale()) return false;
			const notice = manifestProject.reread(read, picked);
			if (notice.state === "unchanged") return true;
			manifestProject.notice = notice;
		} catch (cause) {
			if (!stale()) manifestProject.notice = { state: "failed", message: cause instanceof SelectionError ? cause.message : "The selection could not be read." };
		} finally {
			if (mine === this.current) this.reading = false;
		}
		return false;
	}

	/** Reads a new selection of the project, and also says when nothing changed. */
	async reload(picked: readonly PickedFile[]) {
		if (await this.read(picked)) manifestProject.notice = { state: "unchanged" };
	}

	stop() {
		this.current += 1;
		this.reading = false;
	}
}
