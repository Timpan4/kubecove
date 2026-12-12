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
let refusal = $state.raw<{ resume?: () => void; current?: () => boolean } | null>(null);
let closeRefusalRevision = 0;

/** A refused close or relaunch supersedes older reviews, even after Discard or Stay. */
export function yamlDraftCloseRevision(): number {
	return closeRefusalRevision;
}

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
		clearYamlDraftNotice();
	};
}

/** Only explicit navigation supplies a continuation. Close-window and relaunch checks never do. */
export function canLeaveYamlDraft(resume?: () => void, current?: () => boolean): boolean {
	if (!hasBlockingDraft()) return true;
	if (!resume) closeRefusalRevision++;
	refusal = resume && canDiscardCurrentDrafts() ? { resume, current } : {};
	return false;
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

/** Take the request before resetting editors, which also clear the notice. */
export function discardOpenDrafts(): void {
	if (!refusal || !canDiscardCurrentDrafts()) return;
	const { resume, current } = refusal;
	clearYamlDraftNotice();
	if (current && !current()) return;
	for (const entry of openDrafts) {
		if (entry.dirty()) entry.discard();
	}
	if (!hasBlockingDraft()) resume?.();
}

export function clearYamlDraftNotice(): void {
	refusal = null;
}

/** An intervening apply invalidates the request even if it later fails. */
export function syncYamlDraftNotice(): void {
	if (!refusal) return;
	if (!hasBlockingDraft()) clearYamlDraftNotice();
	else if (refusal.resume && !canDiscardCurrentDrafts()) refusal = {};
}

export function hasBlockingDraft(): boolean {
	for (const entry of openDrafts) {
		if (entry.dirty()) return true;
	}
	return false;
}

export const yamlDraftNotice = {
	get current(): string | null {
		if (!refusal || !hasBlockingDraft()) return null;
		return canDiscardCurrentDrafts() ? UNSAVED_YAML_DRAFT_NOTICE : APPLYING_DRAFT_NOTICE;
	},
	get canDiscard(): boolean {
		return !!refusal && canDiscardCurrentDrafts();
	},
};
