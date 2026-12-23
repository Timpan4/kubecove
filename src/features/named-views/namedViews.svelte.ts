import { workspaceStore } from "@/features/workspaces/workspaceStore";
import {
	addNamedView, deleteNamedView, lostContextReason, type NamedView, type NamedViewQuestion, namedViewContexts, namedViewNameError,
	readNamedViews, renameNamedView, type TemporaryContext,
} from "@/lib/named-views";
import type { JsonValue } from "@/lib/types";
import type { SavedWorkspace } from "@/lib/workspace-model";

/** The workspace's named views and the dialog that lists them. */
export function namedViewsController(
	getWorkspace: () => SavedWorkspace,
	getContexts: () => readonly string[],
	getTemporaryContext: () => TemporaryContext | null,
	navigate: (view: NamedView) => void,
	/** A view got a new name, or was deleted when `name` is null. */
	onStored: (id: string, name: string | null) => void,
) {
	const list = $derived(readNamedViews(getWorkspace().namedViews));
	let open = $state(false);
	let error = $state<string | null>(null);

	function store(change: (stored: JsonValue[]) => JsonValue[]): string | null {
		try {
			workspaceStore.updateNamedViews(getWorkspace().id, change);
			return null;
		} catch {
			return "The change could not be saved in this browser.";
		}
	}

	return {
		get views() { return list.views; },
		get unsupported() { return list.unsupported; },
		get open() { return open; },
		set open(value: boolean) { open = value; if (!value) error = null; },
		get error() { return error; },
		clearError() { error = null; },
		show() { error = null; open = true; },
		openView(view: NamedView) {
			const { available, missing } = namedViewContexts(view, getContexts());
			if (!available.length) {
				// Opening it anyway would either show nothing or fall back to a scope the user did not save.
				error = `View "${view.name}" did not open. ${missing.map((context) => `${lostContextReason(context, getTemporaryContext())}.`).join(" ")}`;
				open = true;
				return;
			}
			error = null;
			open = false;
			navigate(view);
		},
		/** Each change returns why it failed, or null. */
		save(name: string, question: NamedViewQuestion): string | null {
			return namedViewNameError(name, list.views)
				?? store((stored) => addNamedView(stored, { id: crypto.randomUUID(), name, ...question }));
		},
		rename(id: string, name: string): string | null {
			const failed = namedViewNameError(name, list.views, id) ?? store((stored) => renameNamedView(stored, id, name));
			if (failed === null) onStored(id, name.trim());
			return failed;
		},
		remove(id: string): string | null {
			const failed = store((stored) => deleteNamedView(stored, id));
			if (failed === null) onStored(id, null);
			return failed;
		},
	};
}

export type NamedViewsController = ReturnType<typeof namedViewsController>;
