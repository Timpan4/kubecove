import { SvelteSet } from "svelte/reactivity";

// Open YAML and Actions panes register whether they have unsaved local drafts, so actions that
// would close or replace the pane refuse first, as the GPUI inspector's `can_leave` does.
export const UNSAVED_YAML_DRAFT_NOTICE =
	"This local draft has unsaved changes. Discard the local draft before changing target or closing.";
export const APPLYING_DRAFT_NOTICE =
	"An apply is in progress. Wait for it to finish before changing target or closing.";

interface DraftEntry {
	dirty: () => boolean;
	discard: () => void;
	canDiscard: () => boolean;
}

const openDrafts = new SvelteSet<DraftEntry>();
let refused = $state(false);

/** Returns the unregister function. Unregistering clears the notice, as closing the GPUI detail does. */
export function registerYamlDraft(
	dirty: () => boolean,
	discard: () => void,
	canDiscard: () => boolean = () => true,
): () => void {
	const entry: DraftEntry = { dirty, discard, canDiscard };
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

function canDiscardCurrentDrafts(): boolean {
	let anyDirty = false;
	for (const entry of openDrafts) {
		if (!entry.dirty()) continue;
		anyDirty = true;
		if (!entry.canDiscard()) return false;
	}
	return anyDirty;
}

/** Discards all registered dirty drafts when none are locked by an in-flight apply, and clears the notice. */
export function discardOpenDrafts(): void {
	if (!canDiscardCurrentDrafts()) return;
	for (const entry of openDrafts) {
		if (entry.dirty()) entry.discard();
	}
	refused = false;
}

export function clearYamlDraftNotice(): void {
	refused = false;
}

function hasBlockingDraft(): boolean {
	for (const entry of openDrafts) {
		if (entry.dirty()) return true;
	}
	return false;
}

export const yamlDraftNotice = {
	get current(): string | null {
		if (!refused || !hasBlockingDraft()) return null;
		return canDiscardCurrentDrafts() ? UNSAVED_YAML_DRAFT_NOTICE : APPLYING_DRAFT_NOTICE;
	},
	get canDiscard(): boolean {
		return refused && canDiscardCurrentDrafts();
	},
	get hasBlockingDraft(): boolean {
		return hasBlockingDraft();
	},
};
