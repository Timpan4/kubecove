// Failure modes: a typo or an unknown unit silently shows everything; a row without a
// restart count or creation time counts as zero; the two clients drift apart.
import { describe, expect, test } from "bun:test";
import corpus from "@/lib/resource-query-workspace.json";
import type { ResourceSummary } from "@/lib/types";
import { buildResourceTableMembership, buildResourceTableProjection } from "./resourceTableModel";
import { QUERY_FIELDS, matchesResourceQuery, parseResourceQuery, removeQueryTerm, replaceQueryTerm, termText, unreadScopeHints } from "./resourceQuery";

const now = Date.parse(corpus.now);
const rows = corpus.rows.map(({ id, ...row }): ResourceSummary => ({ age: "", health: "unknown", uid: id, ...row }));

describe("shared resource query cases", () => {
	for (const item of corpus.valid) test(`accepts ${JSON.stringify(item.query)}`, () => {
		const query = parseResourceQuery(item.query);
		expect(query.error).toBeNull();
		expect(query.text).toBe(item.text);
		expect(query.terms.map(termText)).toEqual(item.terms);
		expect(rows.filter((row) => matchesResourceQuery(row, query, now)).map((row) => row.uid ?? "")).toEqual(item.matches);
	});
	for (const item of corpus.invalid) test(`rejects ${JSON.stringify(item.query)}`, () => {
		const query = parseResourceQuery(item.query);
		expect(query.error).toBe(item.error);
		expect(rows.some((row) => matchesResourceQuery(row, query, now))).toBe(false);
	});
	test("the filter controls edit the query text", () => {
		for (const item of corpus.replace) {
			const field = QUERY_FIELDS.find((candidate) => candidate === item.field);
			if (!field) throw new Error(`Unknown field in the shared cases: ${item.field}`);
			expect(replaceQueryTerm(item.query, field, item.term)).toBe(item.result);
		}
		expect(removeQueryTerm("kind=Pod api age<2h", 1)).toBe("kind=Pod api");
	});
	test("a filter outside the scope says it was not read", () => {
		for (const item of corpus.unread) expect(unreadScopeHints(parseResourceQuery(item.query), corpus.scope)).toEqual(item.hints);
	});
});

test("the table applies filters and text together, and shows no rows for an invalid query", () => {
	const projection = buildResourceTableProjection(rows, true);
	const names = (search: string) => buildResourceTableMembership(projection, { search, gitOpsFilter: "", healthFilter: "all", contextFilter: new Set() }).filteredRows.map((row) => row.name);
	expect(names("kind=Pod api-2")).toEqual(["api-2"]);
	expect(names("age<2x")).toEqual([]);
	expect(names("payments")).toEqual(["api-1", "api-2"]);
});
