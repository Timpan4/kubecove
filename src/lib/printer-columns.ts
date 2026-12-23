import { isString } from "./type-guards";
import type { ResourceSummary } from "./types";

/** The columns a custom resource's served version declares, as `printer_columns.rs` in the models crate. */
export interface PrinterColumn {
	name: string;
	type: "integer" | "number" | "string" | "boolean" | "date";
	description?: string;
	/** The definition is malformed or uses a path KubeCove does not read, so every cell is empty. */
	unavailable?: boolean;
}

export interface PrinterColumns {
	items: PrinterColumn[];
	/** Declared columns past the limit, which no row carries. */
	omitted?: number;
	/** Why the definition could not be read. `items` is empty then. */
	unavailable?: PrinterUnavailable;
}

export type PrinterUnavailable = "denied" | "timedOut" | "failed";

/** What a table shows of the columns its rows declare. */
export interface DeclaredColumns {
	items: PrinterColumn[];
	omitted: number;
	/** The contexts whose definition could not be read, by reason. */
	unavailable: Map<PrinterUnavailable, Set<string>>;
	/** How many contexts the rows come from. */
	contexts: number;
}

export interface PrinterCell {
	/** The value as the table shows it. A date is relative to when its row was read. */
	text: string;
	/** A date's value in UTC. */
	time?: string;
	truncated?: boolean;
}

export interface PrinterCells {
	columns: PrinterColumns;
	/** One entry per column, null where the object has no value to show. */
	cells: (PrinterCell | null)[];
}

export type PrinterSortColumn = `printer:${PrinterColumn["type"]}:${string}`;

const NO_COLUMNS: DeclaredColumns = { items: [], omitted: 0, unavailable: new Map(), contexts: 0 };

const isSameColumn = (left: PrinterColumn, right: PrinterColumn) => left.name === right.name && left.type === right.type;

/**
 * The declared columns of a table whose rows are all one custom kind. Clusters
 * can serve different definitions of the kind, so each contributes the columns
 * the ones before it lack.
 */
export function declaredTableColumns(rows: readonly ResourceSummary[]): DeclaredColumns {
	const first = rows[0];
	if (!first?.dynamic) return NO_COLUMNS;
	const items: PrinterColumn[] = [];
	let omitted = 0;
	const unavailable: DeclaredColumns["unavailable"] = new Map();
	const contexts = new Set<string>();
	for (const row of rows) {
		if (row.kind !== first.kind || row.group !== first.group) return NO_COLUMNS;
		contexts.add(row.cluster);
		const columns = row.printer?.columns;
		if (!columns) continue;
		for (const [index, column] of columns.items.entries()) {
			if (items[index] && isSameColumn(items[index], column)) continue;
			if (!items.some((known) => isSameColumn(known, column))) items.push(column);
		}
		omitted = Math.max(omitted, columns.omitted ?? 0);
		if (columns.unavailable) {
			const affected = unavailable.get(columns.unavailable);
			if (affected) affected.add(row.cluster);
			else unavailable.set(columns.unavailable, new Set([row.cluster]));
		}
	}
	return { items, omitted, unavailable, contexts: contexts.size };
}

const UNAVAILABLE = {
	denied: "you have no permission to read this kind's definition",
	timedOut: "reading this kind's definition took too long",
	failed: "this kind's definition could not be read",
} satisfies Record<PrinterUnavailable, string>;

/** What the table summary says of declared columns it does not show. It names contexts only when their results differ. */
export function declaredColumnsNote({ omitted, unavailable, contexts }: DeclaredColumns): string {
	const past = omitted ? ` · ${omitted} more declared column${omitted === 1 ? "" : "s"} not shown` : "";
	const notes = [...unavailable].map(([reason, affected]) => {
		const scope = affected.size < contexts ? ` in ${[...affected].sort().join(", ")}` : "";
		return ` · Declared columns unavailable${scope}: ${UNAVAILABLE[reason]}`;
	});
	return past + notes.sort().join("");
}

/** The row's cell under `column`, which its own definition may hold at another place or not at all. */
export function printerCell(row: ResourceSummary, column: PrinterColumn): PrinterCell | null {
	const index = row.printer?.columns.items.findIndex((own) => isSameColumn(own, column)) ?? -1;
	return row.printer?.cells[index] ?? null;
}

export function printerCellTitle(row: ResourceSummary, column: PrinterColumn): string {
	const cell = printerCell(row, column);
	if (cell) return cell.truncated ? `${cell.text} (value shortened)` : cell.text;
	// Another cluster can declare the same column with a path that KubeCove reads.
	return row.printer?.columns.items.find((own) => isSameColumn(own, column))?.unavailable ? "KubeCove cannot read this column's definition" : "No value to show";
}

const BUILT_IN_HEADERS = new Set(["Name", "Status", "Context", "Namespace", "Kind", "Ready", "Restarts", "CPU", "Memory", "Owner", "Age"]);

/** The column's name, with its type when another header of the table has the same name. */
export function printerColumnLabel(column: PrinterColumn, items: readonly PrinterColumn[]): string {
	const isShared = BUILT_IN_HEADERS.has(column.name) || items.some((other) => other.name === column.name && other.type !== column.type);
	return isShared ? `${column.name} (declared ${column.type})` : column.name;
}

export const printerSortColumn = (column: PrinterColumn): PrinterSortColumn => `printer:${column.type}:${column.name}`;

export function isPrinterSortColumn<Value>(value: Value): value is Value & PrinterSortColumn {
	// The backend keeps 64 characters of a name and marks a longer one with "…".
	return isString(value) && /^printer:(integer|number|string|boolean|date):.{1,65}$/su.test(value);
}

/** Whether custom resources were read and none of them declares `id`. */
export function printerSortMissing(rows: readonly ResourceSummary[], id: PrinterSortColumn): boolean {
	return rows.some((row) => row.dynamic) && !rows.some((row) => row.printer?.columns.items.some((column) => printerSortColumn(column) === id));
}

export const printerSortName = (id: PrinterSortColumn): string => id.split(":").slice(2).join(":");

/** One value per row for a numeric or date column, or null for a column that sorts as text. A missing value sorts lowest. */
export function printerSortNumbers(rows: readonly ResourceSummary[], id: PrinterSortColumn): Float64Array | null {
	const [, type] = id.split(":", 2);
	if (type === "string" || type === "boolean") return null;
	if (type === "integer") return integerSortNumbers(rows, id);
	return Float64Array.from(rows, (row) => {
		const cell = printerSortCell(row, id);
		if (!cell) return Number.NEGATIVE_INFINITY;
		const value = type === "date" ? Date.parse(cell.time ?? "") : Number(cell.text);
		// A shortened number does not parse, and NaN would rank above every value.
		return Number.isNaN(value) ? Number.NEGATIVE_INFINITY : value;
	});
}

/** The integers, or their positions in ascending order when a double cannot hold each of them exactly. */
function integerSortNumbers(rows: readonly ResourceSummary[], id: PrinterSortColumn): Float64Array {
	const texts = rows.map((row) => {
		const text = printerSortCell(row, id)?.text;
		return text !== undefined && /^-?\d+$/.test(text) ? text : null;
	});
	const numbers = Float64Array.from(texts, (text) => (text === null ? Number.NEGATIVE_INFINITY : Number(text)));
	if (texts.every((text, index) => text === null || Number.isSafeInteger(numbers[index]))) return numbers;
	const exact = texts.map((text) => (text === null ? null : BigInt(text)));
	const distinct = Array.from(new Set(exact.filter((value) => value !== null))).sort((left, right) => (left < right ? -1 : left > right ? 1 : 0));
	const positions = new Map(distinct.map((value, index) => [value, index]));
	return Float64Array.from(exact, (value) => (value === null ? Number.NEGATIVE_INFINITY : positions.get(value) ?? Number.NEGATIVE_INFINITY));
}

export function printerSortCell(row: ResourceSummary, id: PrinterSortColumn): PrinterCell | null {
	const index = row.printer?.columns.items.findIndex((column) => printerSortColumn(column) === id) ?? -1;
	return row.printer?.cells[index] ?? null;
}
