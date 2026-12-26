import {
	Activity, ArrowRightLeft, Box, Boxes, Clock, Database, FileCodeCorner, FileCog, FilePenLine, Folder, FolderOpen,
	GitBranch, GitCompareArrows, HardDrive, Layers, LockKeyhole, Network, Package, PanelsTopLeft,
	Rocket, RotateCcw, Server, Settings, Shield, SlidersHorizontal, Table2, Waypoints, Wrench,
} from "lucide-svelte";
import { resourceKey } from "@/lib/resource-identity";
import type { ResourceSummary } from "@/lib/types";
import type { PaletteCommand } from "./actions";
import type { PaletteNavigationEntry } from "./entries";

export const filters = ["All", "Actions", "Views", "Resources", "Namespaces"] as const;
export type PaletteFilter = (typeof filters)[number];
export type Category = Exclude<PaletteFilter, "All">;

export interface Result {
	id: string;
	label: string;
	title: string;
	icon: typeof Box;
	meta: string[];
	description: string;
	fields: Record<string, string>;
	open: string;
	run: () => void;
}

const icons = new Map<string, typeof Box>([
	["Settings", Settings], ["Back to app", Settings], ["Open Workspaces", PanelsTopLeft],
	["Workspace Overview", Table2], ["Cluster Overview", Network], ["Network", Network],
	["Workloads", Boxes], ["Deployment", Rocket], ["ReplicaSet", Layers], ["DaemonSet", Layers],
	["StatefulSet", Layers], ["HorizontalPodAutoscaler", Layers], ["PodDisruptionBudget", Shield], ["ResourceQuota", SlidersHorizontal], ["Job", Clock], ["CronJob", Clock], ["Service", Waypoints],
	["Ingress", Waypoints], ["NetworkPolicy", Waypoints], ["Port Forwards", Waypoints], ["Node", Server],
	["StorageClass", HardDrive], ["Storage", HardDrive], ["PersistentVolume", Database],
	["PersistentVolumeClaim", Database], ["Secret", LockKeyhole], ["Config", FileCog],
	["ConfigMap", FileCog], ["GitOps", GitBranch], ["Incidents", Activity], ["RBAC", Shield],
	["Helm", Package], ["Releases", Package], ["Install chart", Package], ["Fleet", Server], ["Manifests", FolderOpen],
	["Definitions", FilePenLine], ["Administration", Wrench],
]);

type ResourcePreviewFields = {
	Kind: string;
	Context: string;
	Namespace?: string;
	"API version"?: string;
};

export function resourceResult(row: ResourceSummary, run: () => void): Result {
	const { cluster, namespace, kind, name, apiVersion } = row;
	const fields: ResourcePreviewFields = { Kind: kind, Context: cluster };
	if (namespace) fields.Namespace = namespace;
	if (apiVersion) fields["API version"] = apiVersion;
	const meta = namespace ? [cluster, namespace, kind] : [cluster, kind];
	return {
		id: `resource:${resourceKey(row)}`, title: name, label: [name, ...meta].join(" "),
		icon: icons.get(kind) ?? Box, meta, fields, run,
		description: `Inspect this ${kind} in the active workspace.`, open: "Inspect resource",
	};
}

export function namespaceResult(name: string, context: string, run: () => void): Result {
	return {
		id: `namespace:${name}`, title: name, label: name, icon: Folder, meta: [context],
		description: "Browse resources in this namespace.", fields: { Context: context },
		open: "Open namespace", run,
	};
}

type NavigationPreviewFields = { Context: string; Section?: string };

export function navigationResult(entry: PaletteNavigationEntry, context: string, run: () => void): Result {
	const { id, label, action } = entry;
	const [parent, child] = label.split(" › ");
	const title = child ?? label;
	const fields: NavigationPreviewFields = { Context: context };
	let description = `Open the ${title} view.`;
	if (child) {
		fields.Section = parent;
		description = `Browse ${child} in ${parent}.`;
	} else if (action === "launcher") description = "Choose a saved workspace or open a new one.";
	else if (action === "settings") description = title === "Settings"
		? "Change appearance and workspace preferences."
		: "Return to the active workspace.";
	return { id, label, title, icon: icons.get(title) ?? Box, meta: child ? [parent] : [], fields, description, open: "Open", run };
}

export function commandResult(command: PaletteCommand, context: string, contexts: readonly string[], run: () => void): Result {
	const { id, label, target } = command;
	if (!target) return {
		id, label, title: label, icon: GitCompareArrows, meta: [], fields: { Contexts: contexts.join(", ") },
		description: "Compare resources across workspace contexts.", open: "Open", run,
	};
	if (target.command === "context") return {
		id, label, title: "Switch context", icon: ArrowRightLeft, meta: [target.name],
		fields: { From: context, To: target.name }, description: "Change the active cluster for this workspace.",
		open: "Switch context", run,
	};
	const { cluster, namespace, kind, name } = target.resource;
	const logs = target.command === "logs";
	const path = `${namespace}/${name}`;
	return {
		id, label, title: label.split(" · ")[0], icon: logs ? FileCodeCorner : target.command === "scale" ? SlidersHorizontal : RotateCcw,
		meta: cluster === context ? [path] : [cluster, path],
		fields: { Context: cluster, Namespace: namespace ?? "", Kind: kind, Name: name },
		description: logs ? "Read logs for the selected resource." : "Open the Actions tab to review this change.",
		open: logs ? "Open logs" : "Open actions", run,
	};
}
