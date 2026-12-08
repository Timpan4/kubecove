import { SvelteSet } from "svelte/reactivity";

// Open YAML and Actions panes register whether they have unsaved local drafts, so actions that
// would close or replace the pane refuse first, as the GPUI inspector's `can_leave` does.
export const UNSAVED_YAML_DRAFT_NOTICE =
	"This local draft has unsaved changes. Discard the local draft before changing target or closing.";

interface DraftEntry {
	dirty: () => boolean;
	discard?: () => void;
}

const openDrafts = new SvelteSet<DraftEntry>();
let refused = $state(false);

/** Returns the unregister function. Unregistering clears the notice, as closing the GPUI detail does. */
export function registerYamlDraft(dirty: () => boolean, discard?: () => void): () => void {
	const entry: DraftEntry = { dirty, discard };
	openDrafts.add(entry);
	return () => {
		openDrafts.delete(entry);
		refused = false;
	};
}

/** True when no open draft has unsaved changes. Otherwise shows the notice and returns false. */
export function canLeaveYamlDraft(): boolean {
	for (const entry of openDrafts) {
		if (entry.dirty()) {
			refused = true;
			return false;
		}
	}
	return true;
}

/** Discards all registered dirty drafts and clears the draft notice. */
export function discardOpenDrafts(): void {
	for (const entry of openDrafts) {
		if (entry.dirty()) entry.discard?.();
	}
	refused = false;
}

export function clearYamlDraftNotice(): void {
	refused = false;
}

export const yamlDraftNotice = {
	get current(): string | null {
		return refused ? UNSAVED_YAML_DRAFT_NOTICE : null;
	},
};
