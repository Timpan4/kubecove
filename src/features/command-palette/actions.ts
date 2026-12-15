import { resourceActionRows } from "@/features/resource-detail/resource-actions-model";
import { resourceKey } from "@/lib/resource-identity";
import type { ClusterContext, ResourceSummary } from "@/lib/types";
import type { WorkspaceReadContext } from "@/lib/workspaceReadContext";

export type DetailCommand = "logs" | "restart" | "scale";

export interface PaletteDetailTarget {
	resource: ResourceSummary;
	canShowLogs: boolean;
	open: (command: DetailCommand) => void;
}

export interface PaletteCommand {
	id: string;
	label: string;
	target?: { command: DetailCommand; resource: ResourceSummary } | { command: "context"; name: string };
	run: () => void;
}

/** Only the mounted inspector can offer commands for its current resource. */
export function detailCommands(
	target: PaletteDetailTarget | null,
	scope: WorkspaceReadContext,
): PaletteCommand[] {
	if (!target || !scope.sourceReady) return [];
	const { resource, open } = target;
	const { cluster, namespace, name, kind, apiVersion } = resource;
	if (!namespace || !name || !cluster || !scope.clusterContexts.includes(cluster) || resource.dynamic) return [];
	const version = kind === "Pod" || kind === "Service" ? "v1" : "apps/v1";
	if (apiVersion !== undefined && apiVersion !== version) return [];
	if (resource.group && resource.group !== (version === "v1" ? "core" : "apps")) return [];

	const commands: PaletteCommand[] = [];
	const add = (command: DetailCommand, title: string) => {
		commands.push({
			id: `action:${command}:${resourceKey(resource)}`,
			label: `${title} · ${kind} ${namespace}/${name} · ${cluster}`,
			target: { command, resource },
			run: () => open(command),
		});
	};
	if (target.canShowLogs) add("logs", "Open logs");
	const rows = resourceActionRows(resource);
	if (rows.some((row) => row.id === "restart")) add("restart", "Restart");
	if (rows.some((row) => row.id === "replicas")) add("scale", "Scale");
	return commands;
}

export function contextCommands(
	contexts: readonly ClusterContext[],
	current: string,
	query: string,
	change: (name: string) => void,
): PaletteCommand[] {
	const term = query.trim().toLowerCase();
	const commands: PaletteCommand[] = [];
	for (const { name } of contexts) {
		if (!name || name === current) continue;
		if (!`switch context ${name.toLowerCase()}`.includes(term)) continue;
		const label = `Switch context · ${name}`;
		commands.push({ id: `action:context:${name}`, label, target: { command: "context", name }, run: () => change(name) });
		if (commands.length === 8) break;
	}
	return commands;
}
