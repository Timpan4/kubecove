import { resourceKey } from "./resource-identity";
import type { ResourceSummary } from "./types";

export interface ResourceCompareSide {
	cluster: string;
	apiVersion: string;
	kind: string;
	namespace: string | null;
	name: string;
	uid: string;
	readAt: string;
	document: string;
}

export type SideFailure = "denied" | "missing" | "stale" | "failed";

export type SideCheck = { ok: true } | { ok: false; reason: "stale" | "failed" };

export function compareOptionLabel(row: ResourceSummary): string {
	return `${row.cluster} · ${row.namespace ?? "cluster-scoped"} · ${row.name}`;
}

/**
 * Other loaded objects of the same kind and apiVersion that can be compared with `resource`.
 * Identity follows ADR 0033: the same name in another context is a different row. Secrets are never compared.
 */
export function compareCandidates(
	resource: ResourceSummary,
	candidates: readonly ResourceSummary[],
): ResourceSummary[] {
	if (resource.dynamic || resource.kind === "Secret") return [];
	const self = resourceKey(resource);
	const seen = new Set<string>();
	const rows: ResourceSummary[] = [];
	for (const row of candidates) {
		if (row.dynamic) continue;
		if (row.kind !== resource.kind || (row.apiVersion ?? "") !== (resource.apiVersion ?? "")) continue;
		const key = resourceKey(row);
		if (key === self || seen.has(key)) continue;
		seen.add(key);
		rows.push(row);
	}
	return rows;
}

/**
 * Checks that a returned copy is the object that was requested. A different UID means the object
 * was replaced after the list loaded, so the copy is stale. Any other mismatch is a failed read.
 * A missing apiVersion on the row cannot be checked and is skipped, not defaulted.
 */
export function checkSideIdentity(row: ResourceSummary, side: ResourceCompareSide): SideCheck {
	if (
		!side || side.cluster !== row.cluster ||
		side.kind !== row.kind ||
		side.name !== row.name ||
		(row.apiVersion !== undefined && side.apiVersion !== row.apiVersion) ||
		side.namespace !== row.namespace ||
		!side.apiVersion || !side.uid || !Number.isFinite(Date.parse(side.readAt)) || typeof side.document !== "string" || !side.document.trim()
	) {
		return { ok: false, reason: "failed" };
	}
	if (row.uid && side.uid !== row.uid) return { ok: false, reason: "stale" };
	return { ok: true };
}

export function classifySideError(error: unknown): SideFailure | "cancelled" {
	if (isAbortError(error)) return "cancelled";
	const kind = isRecord(error) ? error.kind : undefined;
	if (kind === "cancelled") return "cancelled";
	if (kind === "forbidden") return "denied";
	if (kind === "notFound") return "missing";
	return "failed";
}

function isAbortError(error: unknown): boolean {
	return isRecord(error) && error.name === "AbortError";
}

function isRecord(value: unknown): value is Record<string, unknown> {
	return typeof value === "object" && value !== null && !Array.isArray(value);
}
