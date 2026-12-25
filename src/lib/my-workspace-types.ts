import type { JsonObject } from "./types";

/** A saved workspace on the server, `workspaces.kubecove.io` (ADR 0056). */
export interface MyWorkspace {
	id: string;
	/** The JSON of a `SavedWorkspace`. Validate it before use, because any client may have written it. */
	document: JsonObject;
}

export interface MyWorkspaces {
	/** False where the server identifies no person or keeps no workspaces. */
	available: boolean;
	workspaces: MyWorkspace[];
}

export interface MyWorkspaceUpdate {
	id: string;
	/** The document this change started from. Null creates the workspace. */
	base: JsonObject | null;
	document: JsonObject;
}

export type MyWorkspaceSaved =
	/** What is stored now, with other clients' changes to other fields. */
	| { outcome: "saved"; document: JsonObject }
	/** Another client changed the same field. Nothing was saved. */
	| { outcome: "conflict"; document: JsonObject }
	/** Another client deleted the workspace. Nothing was saved. */
	| { outcome: "deleted" };
