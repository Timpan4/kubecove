import { isBoolean, isRecord, isString } from "./type-guards";
import { CLUSTER_SCOPED_KINDS, type DiscoveredResourceKind, type ResourceKindSelection, SUPPORTED_KINDS } from "./types";

/** Parsers for resource browser values that are stored in session state or in a named view. */

export const RESOURCE_HEALTH_FILTERS = [
	"all",
	"healthy",
	"attention",
	"degraded",
	"unknown",
	"notEvaluated",
	"restarted",
] as const;

export const RESOURCE_SORT_COLUMNS = [
	"name", "context", "namespace", "kind", "status", "ready", "restarts", "age", "cpu", "memory",
] as const;

export function parseDiscoveredResourceKind<Value>(value: Value): DiscoveredResourceKind | null {
	if (!isRecord(value)) return null;
	const { group, version, apiVersion, kind, plural, shortNames, namespaced } = value;
	if (
		!isString(version) || !version || !isString(apiVersion) || !apiVersion ||
		!isString(kind) || !kind || !isString(plural) || !plural || !isBoolean(namespaced)
	) return null;
	return {
		group: isString(group) ? group : "",
		version,
		apiVersion,
		kind,
		plural,
		shortNames: Array.isArray(shortNames) ? shortNames.filter(isString) : [],
		namespaced,
	};
}

const BUILT_IN_KINDS = [...SUPPORTED_KINDS, ...CLUSTER_SCOPED_KINDS];

export function parseResourceKindSelection<Value>(value: Value): ResourceKindSelection | null {
	if (!isString(value)) return parseDiscoveredResourceKind(value);
	return BUILT_IN_KINDS.find((kind) => kind === value) ?? null;
}
