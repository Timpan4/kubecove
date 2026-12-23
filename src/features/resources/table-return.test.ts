import { expect, test } from "bun:test";
import { tableReturns } from "./table-return";

const at = (key: string, scrollTop: number, page = 0) => ({ key, page, scrollTop });

test("closing goes back to the row that showed, not to one whose opening was cancelled", () => {
	const returns = tableReturns();
	returns.open(at("a", 300), false);
	returns.shown("a");
	// Unsaved changes in A keep it open after a click on B.
	returns.open(at("b", 40), true);
	returns.shown("a");
	expect(returns.closed()).toEqual(at("a", 300));
	// The map can show B later. The cancelled click says nothing about that visit.
	returns.shown("b");
	expect(returns.closed()).toBeNull();
});

test("another row of the same page keeps the first scroll position, and one of another page does not", () => {
	const returns = tableReturns();
	returns.open(at("a", 300), false);
	returns.shown("a");
	returns.open(at("b", 40), true);
	returns.shown("b");
	returns.open(at("c", 700, 1), true);
	returns.shown("c");
	expect(returns.closed()).toEqual(at("c", 700, 1));
	returns.open(at("a", 300), false);
	returns.shown("a");
	returns.open(at("b", 40), true);
	returns.shown("b");
	expect(returns.closed()).toEqual(at("b", 300));
});

test("details opened from the map do not use the position of an earlier visit", () => {
	const returns = tableReturns();
	returns.open(at("a", 300), false);
	returns.shown("a");
	returns.closed();
	returns.shown("a");
	expect(returns.closed()).toBeNull();
});
