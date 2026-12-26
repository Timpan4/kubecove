import { isBuiltinOperationTarget, resourceActionRows } from "@/features/resource-detail/resource-actions-model";
import type { PlanIntent, PlanSelectedObject } from "@/lib/plans-types";
import { resourceKey } from "@/lib/resource-identity";
import type { ResourceActionKind, ResourceSummary } from "@/lib/types";

// Rows picked in the resource table for one Plan. A row is picked as one exact object: its context,
// name and UID. An object that was replaced under the same name is another one, so it is not picked.

export type ResourceSelection = ReadonlyMap<string, ResourceSummary>;

/** Null when the row has no UID, because nothing then binds the pick to this object. */
export const selectionKey = (row: ResourceSummary): string | null => (row.uid ? `${resourceKey(row)}:${row.uid}` : null);

export function setSelected(selection: ResourceSelection, rows: readonly ResourceSummary[], selected: boolean): ResourceSelection {
	const next = new Map(selection);
	for (const row of rows) {
		const key = selectionKey(row);
		if (key === null) continue;
		if (selected) next.set(key, row);
		else next.delete(key);
	}
	return next;
}

/** Drops objects that no longer exist and takes newer rows of the others. Returns the same map when nothing changed. */
export function currentSelection(selection: ResourceSelection, rows: readonly ResourceSummary[]): ResourceSelection {
	if (!selection.size) return selection;
	const next = new Map<string, ResourceSummary>();
	const found = new Map<string, ResourceSummary>();
	for (const row of rows) {
		const key = selectionKey(row);
		if (key !== null && selection.has(key)) found.set(key, row);
	}
	let changed = false;
	for (const [key, row] of selection) {
		const live = found.get(key);
		if (live !== row) changed = true;
		if (live) next.set(key, live);
	}
	return changed ? next : selection;
}

/** The rows from the anchor to the target in table order. Only the target when the anchor is not shown. */
export function selectionRange(shown: readonly ResourceSummary[], anchor: string | null, target: ResourceSummary): ResourceSummary[] {
	const to = shown.indexOf(target);
	const from = anchor === null ? -1 : shown.findIndex((row) => selectionKey(row) === anchor);
	if (from < 0 || to < 0) return [target];
	return shown.slice(Math.min(from, to), Math.max(from, to) + 1);
}

const BULK_ACTIONS = [
	["restart", "Restart"],
	["pause", "Pause rollout"],
	["resume", "Resume rollout"],
	["delete", "Delete"],
] as const satisfies readonly (readonly [ResourceActionKind, string])[];

export type BulkAction = (typeof BULK_ACTIONS)[number][0];

export interface BulkActions {
	actions: { action: BulkAction; label: string }[];
	/** Why there is none. */
	reason: string | null;
}

/** Actions that every picked object has. An edit or a rollback needs input per object, so neither is here. */
export function bulkActions(rows: readonly ResourceSummary[]): BulkActions {
	const [first] = rows;
	if (!first) return { actions: [], reason: null };
	if (rows.some(({ cluster }) => cluster !== first.cluster)) return { actions: [], reason: "Pick objects of one context. A Plan runs in one context." };
	const allows = (row: ResourceSummary, action: BulkAction) => {
		// The rollout row pauses and resumes.
		const wanted = action === "resume" ? "pause" : action;
		return resourceActionRows(row).some((candidate) => candidate.action === wanted);
	};
	const actions = BULK_ACTIONS.filter(([action]) => rows.every((row) => isBuiltinOperationTarget(row) && allows(row, action)));
	return {
		actions: actions.map(([action, label]) => ({ action, label })),
		reason: actions.length ? null : "No bulk action works for every picked object.",
	};
}

const API_VERSIONS = new Map([["Deployment", "apps/v1"], ["StatefulSet", "apps/v1"], ["DaemonSet", "apps/v1"]]);

/** Targets in table order, then the picked rows that the table does not show. */
export function bulkIntent(action: BulkAction, selection: ResourceSelection, order: readonly ResourceSummary[]): PlanIntent {
	const rest = new Map(selection);
	const sorted: ResourceSummary[] = [];
	for (const row of order) {
		const key = selectionKey(row);
		if (key !== null && rest.delete(key)) sorted.push(row);
	}
	const targets = [...sorted, ...rest.values()].flatMap(({ uid, apiVersion, kind, namespace, name }): PlanSelectedObject[] => uid ? [{
		apiVersion: apiVersion ?? API_VERSIONS.get(kind) ?? "v1", kind, ...(namespace && { namespace }), name, uid,
	}] : []);
	return { source: "bulkAction", action, targets };
}
