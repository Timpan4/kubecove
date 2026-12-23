import { expect, test } from "bun:test";
import { declaredColumnsNote, declaredTableColumns, isPrinterSortColumn, printerCell, printerCellTitle, type PrinterColumn, printerColumnLabel, type PrinterUnavailable, printerSortColumn, printerSortNumbers } from "./printer-columns";
import type { ResourceSummary } from "./types";

const column = (name: string, type: PrinterColumn["type"]): PrinterColumn => ({ name, type });
function row(kind: string, group: string, items: PrinterColumn[], texts: (string | null)[] = []): ResourceSummary {
	return {
		cluster: "dev", kind, group, name: "a", namespace: "x", age: "1d", health: "unknown", dynamic: true,
		printer: { columns: { items }, cells: items.map((item, index) => {
			const text = texts[index] ?? null;
			if (text === null) return null;
			return item.type === "date" ? { text, time: text } : { text };
		}) },
	};
}

// Failure modes: a table of several kinds or API groups shows one kind's columns;
// a second cluster's own columns are lost or a shared one repeats; a value appears
// under another column of a differently ordered definition.
test("one custom kind shows the columns every cluster declares", () => {
	const east = row("Widget", "g.io", [column("Size", "integer"), column("Phase", "string")], ["4", "Up"]);
	const west = row("Widget", "g.io", [column("Phase", "string"), column("Size", "string")], ["Down", "big"]);
	const { items } = declaredTableColumns([east, west]);
	expect(items.map(printerSortColumn)).toEqual(["printer:integer:Size", "printer:string:Phase", "printer:string:Size"]);
	expect(items.map((item) => printerCell(west, item)?.text)).toEqual([undefined, "Down", "big"]);
	expect(declaredTableColumns([east, row("Gadget", "g.io", [column("Size", "integer")])]).items).toEqual([]);
	expect(declaredTableColumns([east, row("Widget", "other.io", [column("Size", "integer")])]).items).toEqual([]);
	expect(declaredTableColumns([{ ...east, dynamic: undefined }]).items).toEqual([]);
});

// Failure modes: one context's denied definition reads as if every context's were,
// or hides another context's own reason.
test("the note names the contexts whose definition could not be read when others differ", () => {
	const read = { ...row("Widget", "g.io", [column("Size", "integer")]), cluster: "east" };
	const unread = (cluster: string, unavailable: PrinterUnavailable): ResourceSummary =>
		({ ...row("Widget", "g.io", []), cluster, printer: { columns: { items: [], unavailable }, cells: [] } });
	const note = (...rows: ResourceSummary[]) => declaredColumnsNote(declaredTableColumns(rows));
	const denied = "you have no permission to read this kind's definition";
	expect(note(unread("west", "denied"), unread("west", "denied"))).toBe(` · Declared columns unavailable: ${denied}`);
	expect(note(unread("west", "denied"), unread("north", "denied"))).toBe(` · Declared columns unavailable: ${denied}`);
	expect(note(unread("west", "denied"), read, unread("north", "denied"), unread("south", "timedOut"))).toBe(
		` · Declared columns unavailable in north, west: ${denied} · Declared columns unavailable in south: reading this kind's definition took too long`,
	);
});

// Failure modes: a missing value or a row of another definition reads as zero or
// NaN, so it lands among the values; the URL state accepts an unknown type.
test("numeric and date sorts put rows without a value lowest", () => {
	const size = [column("Size", "integer")];
	const rows = [row("Widget", "g.io", size, ["10"]), row("Widget", "g.io", size), row("Widget", "g.io", [column("Size", "string")], ["9"])];
	expect([...(printerSortNumbers(rows, "printer:integer:Size") ?? [])]).toEqual([10, -Infinity, -Infinity]);
	const due = [column("Due", "date")];
	const [late, none] = printerSortNumbers([row("Widget", "g.io", due, ["2026-03-01T10:00:00Z"]), row("Widget", "g.io", due)], "printer:date:Due") ?? [];
	expect([late, none]).toEqual([Date.parse("2026-03-01T10:00:00Z"), -Infinity]);
	expect(printerSortNumbers(rows, "printer:string:Size")).toBeNull();
	expect(["printer:date:Due", "printer:object:Due", "printer:date:", "due"].map(isPrinterSortColumn)).toEqual([true, false, false, false]);
});

// Failure mode: a shortened number cannot be parsed, and a negative one sorts above every value.
test("a number that cannot be parsed sorts as missing", () => {
	const ratio = [column("Ratio", "number")];
	const rows = [`-1${"0".repeat(254)}…`, "0", "1.5"].map((text) => row("Widget", "g.io", ratio, [text]));
	expect([...(printerSortNumbers(rows, "printer:number:Ratio") ?? [])]).toEqual([-Infinity, 0, 1.5]);
});

// Failure mode: a double holds both integers as the same value, so the larger sorts first.
test("integers past the exact range of a double keep their order", () => {
	const texts = ["9007199254740993", "9007199254740992", null, "-9007199254740993", "18446744073709551615", "7"];
	const rows = texts.map((text) => row("Widget", "g.io", [column("Size", "integer")], [text]));
	const numbers = printerSortNumbers(rows, "printer:integer:Size") ?? new Float64Array();
	const ascending = texts.map((_, index) => index).sort((left, right) => numbers[left] - numbers[right]);
	expect(ascending.map((index) => texts[index])).toEqual([null, "-9007199254740993", "7", "9007199254740992", "9007199254740993", "18446744073709551615"]);
});

// Failure mode: a name the backend accepts is refused, because an emoji counts as two UTF-16 units.
test("a sort column may have every name the backend sends", () => {
	expect(isPrinterSortColumn(`printer:string:${"😀".repeat(64)}…`)).toBe(true);
	expect(isPrinterSortColumn(`printer:string:${"a".repeat(66)}`)).toBe(false);
});

// Failure mode: a cluster that reads the column blames its definition for a missing
// value, or one that cannot read it reports a missing value.
test("an empty cell is explained by its own cluster's definition", () => {
	const phase = column("Phase", "string");
	const east = row("Widget", "g.io", [{ ...phase, unavailable: true }]);
	const west = row("Widget", "g.io", [phase]);
	for (const merged of [[east, west], [west, east]].map((rows) => declaredTableColumns(rows).items[0])) {
		expect(printerCellTitle(east, merged)).toBe("KubeCove cannot read this column's definition");
		expect(printerCellTitle(west, merged)).toBe("No value to show");
		expect(printerCellTitle(row("Widget", "g.io", []), merged)).toBe("No value to show");
	}
});

test("headers that share a name are told apart by their type", () => {
	const items = [column("Size", "integer"), column("Size", "string"), column("Status", "string"), column("Phase", "string")];
	expect(items.map((item) => printerColumnLabel(item, items))).toEqual(["Size (declared integer)", "Size (declared string)", "Status (declared string)", "Phase"]);
});
