import type { ResourceSummary } from "@/lib/types";
import type { WorkspaceEvent } from "@/lib/workspace-events";
import { builtinTarget } from "../targetCatalog";

export function canInspectTarget(item: WorkspaceEvent, context: string) {
	const { cluster, apiVersion, kind, namespace, name, uid } = item;
	if (!context || cluster !== context || !kind || !apiVersion || !name?.trim() || !uid?.trim()) return false;
	const target = builtinTarget({ kind, apiVersion });
	return Boolean(target && (target.namespaced ? namespace?.trim() : namespace == null));
}

export function matchesTarget(item: WorkspaceEvent, row: ResourceSummary, context: string) {
	return canInspectTarget(item, context) && row.cluster === context &&
		row.apiVersion === item.apiVersion && row.kind === item.kind && row.name === item.name &&
		(row.namespace ?? null) === (item.namespace ?? null) && row.uid === item.uid;
}
