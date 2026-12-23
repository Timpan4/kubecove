import { parseResourceKindSelection, RESOURCE_HEALTH_FILTERS, RESOURCE_SORT_COLUMNS } from "./browser-state-values";
import { kindLabel } from "./kind-identity";
import { isPrinterSortColumn, type PrinterSortColumn } from "./printer-columns";
import { isBoolean, isRecord, isString } from "./type-guards";
import type { JsonValue, ResourceKindSelection } from "./types";

/**
 * A saved resource browser question. It holds the filters and the explicit scope,
 * never cluster objects: opening one reads the cluster again.
 */
export interface NamedView {
	id: string;
	name: string;
	search: string;
	kinds: ResourceKindSelection[];
	sort: { column: (typeof RESOURCE_SORT_COLUMNS)[number] | PrinterSortColumn; desc: boolean };
	health: (typeof RESOURCE_HEALTH_FILTERS)[number];
	gitOpsOwner: string | null;
	contexts: string[];
	/** Only a view saved with every namespace has this. An empty `namespaces` never stands for "all". */
	allNamespaces: boolean;
	namespaces: string[];
}

export type NamedViewQuestion = Omit<NamedView, "id" | "name">;

export const NAMED_VIEW_NAME_LIMIT = 80;

function textList<Value>(value: Value): string[] | null {
	return Array.isArray(value) && value.every((item) => isString(item) && item.length > 0) ? value.filter(isString) : null;
}

/** Null for anything this version cannot open exactly as it was saved. */
export function parseNamedView<Value>(value: Value): NamedView | null {
	if (!isRecord(value) || !isRecord(value.sort)) return null;
	const { id, name, search, gitOpsOwner, allNamespaces } = value;
	const { column: savedColumn, desc } = value.sort;
	const column = isPrinterSortColumn(savedColumn) ? savedColumn : RESOURCE_SORT_COLUMNS.find((candidate) => candidate === savedColumn);
	const health = RESOURCE_HEALTH_FILTERS.find((candidate) => candidate === value.health);
	const contexts = textList(value.contexts);
	const namespaces = textList(value.namespaces);
	const kinds = Array.isArray(value.kinds) ? value.kinds.map(parseResourceKindSelection) : [];
	const readable = kinds.filter((kind): kind is ResourceKindSelection => kind !== null);
	if (
		!isString(id) || !id || !isString(name) || !name.trim() || !isString(search) ||
		!column || !isBoolean(desc) || !health || !(gitOpsOwner === null || isString(gitOpsOwner)) ||
		!isBoolean(allNamespaces) || !contexts?.length || !namespaces ||
		// Either every namespace, or the listed ones. Anything else is ambiguous.
		allNamespaces === namespaces.length > 0 ||
		readable.length === 0 || readable.length !== kinds.length
	) return null;
	return { id, name, search, kinds: readable, sort: { column, desc }, health, gitOpsOwner, contexts, allNamespaces, namespaces };
}

export interface NamedViewList {
	views: NamedView[];
	/** Saved entries this version cannot open. They stay stored as they are. */
	unsupported: number;
}

/** An ID stands for the first entry with it that this version can open. Any other entry with that ID stays as it is. */
export function readNamedViews(stored: readonly JsonValue[] | undefined): NamedViewList {
	const raw = Array.isArray(stored) ? stored : [];
	const views = new Map<string, NamedView>();
	for (const entry of raw) {
		const view = parseNamedView(entry);
		if (view && !views.has(view.id)) views.set(view.id, view);
	}
	return { views: [...views.values()], unsupported: raw.length - views.size };
}

/** The reason a name cannot be used, or null. */
export function namedViewNameError(name: string, views: readonly NamedView[], ownId?: string): string | null {
	const trimmed = name.trim();
	if (!trimmed) return "Enter a name.";
	if ([...trimmed].length > NAMED_VIEW_NAME_LIMIT) return `Use at most ${NAMED_VIEW_NAME_LIMIT} characters.`;
	if (views.some((view) => view.id !== ownId && view.name.trim().toLowerCase() === trimmed.toLowerCase())) {
		return `A view named "${trimmed}" already exists.`;
	}
	return null;
}

export function addNamedView(stored: readonly JsonValue[], view: NamedView): JsonValue[] {
	const { sort, kinds, ...rest } = view;
	return [...stored, { ...rest, name: view.name.trim(), sort: { ...sort }, kinds: kinds.map((kind) => isString(kind) ? kind : { ...kind }) }];
}

/** The entry that `readNamedViews` shows for `id`. */
function positionOf(stored: readonly JsonValue[], id: string): number {
	return stored.findIndex((entry) => parseNamedView(entry)?.id === id);
}

export function renameNamedView(stored: readonly JsonValue[], id: string, name: string): JsonValue[] {
	const position = positionOf(stored, id);
	return stored.map((entry, index) => isRecord(entry) && index === position ? { ...entry, name: name.trim() } : entry);
}

export function deleteNamedView(stored: readonly JsonValue[], id: string): JsonValue[] {
	const position = positionOf(stored, id);
	return stored.filter((_, index) => index !== position);
}

/** The view's contexts that the workspace still has, and the ones it lost. */
export function namedViewContexts(view: NamedView, workspaceContexts: readonly string[]) {
	return {
		available: view.contexts.filter((context) => workspaceContexts.includes(context)),
		missing: view.contexts.filter((context) => !workspaceContexts.includes(context)),
	};
}

/** A context the header switched to without changing the saved workspace. */
export interface TemporaryContext {
	context: string;
	savedContexts: readonly string[];
}

/** Why a context of a view is not shown, without a final stop. */
export function lostContextReason(context: string, temporary: TemporaryContext | null): string {
	return temporary?.savedContexts.includes(context)
		? `Context "${context}" is not shown while the workspace is switched to "${temporary.context}"`
		: `Context "${context}" is not in this workspace`;
}

/**
 * The namespaces an opened view reads: its own selection inside the workspace's
 * limits, where an empty list means every namespace in both. Null means that no
 * selected namespace is in the workspace, so nothing may be read.
 */
export function namespacesInWorkspace(selected: readonly string[], limits: readonly string[]): string[] | null {
	if (!limits.length) return [...selected];
	if (!selected.length) return [...limits];
	const shown = selected.filter((namespace) => limits.includes(namespace));
	return shown.length ? shown : null;
}

function listed(names: readonly string[]): string {
	return names.length > 3 ? `${names.slice(0, 3).join(", ")} +${names.length - 3}` : names.join(", ");
}

/** The saved scope in one line: contexts, namespaces, kinds and search. */
export function namedViewSummary(view: NamedViewQuestion): string {
	const parts = [
		listed(view.contexts),
		view.allNamespaces ? "All namespaces" : listed(view.namespaces),
		listed(view.kinds.map(kindLabel)),
	];
	if (view.search.trim()) parts.push(view.search.trim());
	return parts.join(" · ");
}
