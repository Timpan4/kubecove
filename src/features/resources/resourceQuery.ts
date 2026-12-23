import { isString } from "@/lib/type-guards";
import type { ResourceSummary } from "@/lib/types";

// The GPUI client has the same grammar in `rust/gpui/src/resource_query.rs`.
// `src/lib/resource-query-workspace.json` is the shared contract for both.

export const QUERY_FIELDS = ["kind", "namespace", "context", "name", "restarts", "age"] as const;
export type QueryField = (typeof QUERY_FIELDS)[number];
type Operator = "=" | "!=" | ">" | ">=" | "<" | "<=";

export interface QueryTerm {
	field: QueryField;
	operator: Operator;
	/** The value as typed. */
	value: string;
	/** The restart count, or the age in milliseconds. Zero for text fields. */
	amount: number;
}

export interface ResourceQuery {
	/** What is left for the substring search. */
	text: string;
	terms: QueryTerm[];
	/** An invalid query matches no rows, so a typo is never read as "no filter". */
	error: string | null;
}

const UNIT_MS = new Map([["s", 1000], ["m", 60_000], ["h", 3_600_000], ["d", 86_400_000], ["w", 604_800_000]]);
const ORDERED: readonly Operator[] = ["<", "<=", ">", ">="];

function tokens(query: string): string[] {
	return query.split(/\s+/).filter(Boolean);
}

/** Splits at the first operator into the field, the operator and the value. */
function splitToken(token: string): [name: string, symbol: string, value: string] | null {
	const start = token.search(/[=!<>]/);
	if (start < 0) return null;
	const end = start + (token[start] !== "=" && token[start + 1] === "=" ? 2 : 1);
	const symbol = token.slice(start, end);
	return symbol === "!" ? null : [token.slice(0, start), symbol, token.slice(end)];
}

function fieldOf(token: string): string | null {
	return splitToken(token)?.[0].toLowerCase() ?? null;
}

function operatorFrom(text: string): Operator {
	const known: readonly Operator[] = ["=", "!=", ">", ">=", "<", "<="];
	return known.find((operator) => operator === text) ?? "=";
}

function parseTerm(token: string): QueryTerm | string | null {
	if (/^labels?[:=!<>]/i.test(token)) return `Labels are not on resource rows, so "${token}" cannot filter here.`;
	const match = splitToken(token);
	if (!match) return null;
	const [name, symbol, value] = match;
	if (!name) return "Write a filter without spaces, such as age<2h.";
	const field = QUERY_FIELDS.find((candidate) => candidate === name.toLowerCase());
	if (!field) return `Unknown field "${name}". Use kind, namespace, context, name, restarts or age.`;
	const operator = operatorFrom(symbol);
	if (field === "age" && !ORDERED.includes(operator)) return `age works with <, <=, > and >=, not ${operator}.`;
	if (field !== "age" && field !== "restarts" && ORDERED.includes(operator)) return `${field} works with = and !=, not ${operator}.`;
	if (!value) return `${field} needs a value after ${operator}.`;
	if (field === "restarts") {
		if (!/^\d{1,9}$/.test(value)) return `restarts needs a whole number, such as 3. "${value}" is not valid.`;
		return { field, operator, value, amount: Number(value) };
	}
	if (field === "age") {
		const [, count, unit] = /^(\d{1,6})([smhdw])$/.exec(value) ?? [];
		const unitMs = UNIT_MS.get(unit ?? "");
		if (!unitMs) return `age needs a whole number and a unit: s, m, h, d or w, such as 2h. "${value}" is not valid.`;
		return { field, operator, value, amount: Number(count) * unitMs };
	}
	return { field, operator, value, amount: 0 };
}

export function parseResourceQuery(query: string): ResourceQuery {
	const terms: QueryTerm[] = [];
	const text: string[] = [];
	for (const token of tokens(query)) {
		const parsed = parseTerm(token);
		if (parsed === null) text.push(token);
		else if (isString(parsed)) return { text: "", terms: [], error: parsed };
		else terms.push(parsed);
	}
	// Without a filter the text stays exactly as typed, spaces included.
	return { text: terms.length ? text.join(" ") : query.trim(), terms, error: null };
}

export function termText(term: QueryTerm): string {
	return `${term.field}${term.operator}${term.value}`;
}

function compare(left: number, operator: Operator, right: number): boolean {
	switch (operator) {
		case "=": return left === right;
		case "!=": return left !== right;
		case ">": return left > right;
		case ">=": return left >= right;
		case "<": return left < right;
		case "<=": return left <= right;
	}
}

function matchesTerm(row: ResourceSummary, term: QueryTerm, now: number): boolean {
	const text = (value: string | null, wanted: string) => value !== null && (value === wanted) === (term.operator === "=");
	switch (term.field) {
		case "kind": return text(row.kind.toLowerCase(), term.value.toLowerCase());
		case "namespace": return text(row.namespace, term.value);
		case "context": return text(row.cluster, term.value);
		case "name": return text(row.name, term.value);
		// A row that does not report the value never matches, so a gap is not read as zero.
		case "restarts": return row.restarts !== undefined && row.restarts !== null && compare(row.restarts, term.operator, term.amount);
		case "age": {
			const created = row.createdAt ? Date.parse(row.createdAt) : Number.NaN;
			return !Number.isNaN(created) && compare(Math.max(0, now - created), term.operator, term.amount);
		}
	}
}

export function matchesResourceQuery(row: ResourceSummary, query: ResourceQuery, now = Date.now()): boolean {
	return query.error === null && query.terms.every((term) => matchesTerm(row, term, now));
}

/** Replaces every filter on `field` with `term`, or removes them. */
export function replaceQueryTerm(query: string, field: QueryField, term: string | null): string {
	const kept = tokens(query).filter((token) => fieldOf(token) !== field);
	return [...kept, ...(term ? [term] : [])].join(" ");
}

/** Removes one filter, by its position among the filters. */
export function removeQueryTerm(query: string, position: number): string {
	let seen = -1;
	return tokens(query).filter((token) => fieldOf(token) === null || ++seen !== position).join(" ");
}

/** Filters that can only be empty because the current scope did not read what they name. */
export function unreadScopeHints(
	query: ResourceQuery,
	scope: { kinds: readonly string[]; namespaces: readonly string[]; contexts: readonly string[] },
): string[] {
	const hints = new Set<string>();
	for (const { field, operator, value } of query.terms) {
		if (operator !== "=") continue;
		if (field === "kind" && !scope.kinds.some((kind) => kind.toLowerCase() === value.toLowerCase())) hints.add(`Kind ${value} is not selected, so it was not read.`);
		if (field === "namespace" && scope.namespaces.length && !scope.namespaces.includes(value)) hints.add(`Namespace ${value} is not selected, so it was not read.`);
		if (field === "context" && !scope.contexts.includes(value)) hints.add(`Context ${value} is not in this scope, so it was not read.`);
	}
	return [...hints];
}
