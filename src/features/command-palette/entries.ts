import { INSTALL_CHART_LABEL } from "@/features/helm/helm-nav";
import { buildResourceSearchIndex, type ResourceSearchEntry } from "@/features/resources";
import { gitOpsSelectionResource } from "@/lib/gitops-resource";
import { type KindFetchKey, kindFetchKeys, kindKey, uniqueKinds } from "@/lib/kind-identity";
import { resourceKey } from "@/lib/resource-identity";
import type { ResourceScopeResult } from "@/lib/resource-scope-types";
import {
	SECTIONS,
	type SectionName,
	STATIC_SECTION_NAMES,
	type TreeNodeId,
} from "@/lib/tree-nav";
import {
	type ArgoApplicationSetSummary,
	type ArgoApplicationSummary,
	type ArgoAppProjectSummary,
	CLUSTER_SCOPED_KINDS,
	type DiscoveredResourceKind,
	type ResourceSummary,
	SUPPORTED_KINDS,
} from "@/lib/types";

export type PaletteAction = "settings" | "launcher";

export interface PaletteNavigationEntry {
	id: string;
	label: string;
	searchText: string;
	nodeId: TreeNodeId | null;
	action?: PaletteAction;
}

export function buildGlobalSearchFetchKeys(
	namespaces: string[],
	customResourceKinds: DiscoveredResourceKind[],
	fluxResourceKinds: DiscoveredResourceKind[],
): KindFetchKey[] {
	const providerKinds = uniqueKinds(fluxResourceKinds);
	const providerKeys = new Set(providerKinds.map(kindKey));
	const scopedKinds = uniqueKinds([
		...SUPPORTED_KINDS,
		...CLUSTER_SCOPED_KINDS,
		...customResourceKinds.filter((kind) => !providerKeys.has(kindKey(kind))),
	]);
	return [
		...kindFetchKeys(namespaces, scopedKinds),
		...kindFetchKeys([], providerKinds),
	];
}

export function buildArgoSearchResources(
	applications: ArgoApplicationSummary[],
	applicationSets: ArgoApplicationSetSummary[],
	projects: ArgoAppProjectSummary[],
): ResourceSummary[] {
	return [
		...applications.map((item) =>
			gitOpsSelectionResource({ type: "argoApp", item }),
		),
		...applicationSets.map((item) =>
			gitOpsSelectionResource({ type: "argoAppSet", item }),
		),
		...projects.map((item) =>
			gitOpsSelectionResource({ type: "argoProject", item }),
		),
	];
}

function sectionEntry(section: SectionName): PaletteNavigationEntry {
	const label = SECTIONS[section].label;
	return {
		id: `section:${section}`,
		label,
		searchText: label.toLowerCase(),
		nodeId: { type: "section", section },
	};
}

function kindEntry(section: SectionName, child: string): PaletteNavigationEntry {
	const label = `${SECTIONS[section].label} › ${child}`;
	return {
		id: `kind:${section}:${child}`,
		label,
		searchText: label.toLowerCase(),
		nodeId: {
			type: "kind",
			section,
			namespace: undefined,
			group: undefined,
			kind: child,
		},
	};
}

/**
 * Static navigation targets: every sidebar section and its curated kind
 * children, plus the two top-bar destinations (Settings, Workspaces).
 */
export function buildNavigationEntries(gitOpsVisible: boolean, inSettings = false): PaletteNavigationEntry[] {
	const entries: PaletteNavigationEntry[] = [];
	for (const section of STATIC_SECTION_NAMES) {
		if (section === "argo" && !gitOpsVisible) continue;
		entries.push(sectionEntry(section));
		for (const child of SECTIONS[section].children) {
			entries.push(kindEntry(section, child));
		}
		if (section === "helm") entries.push(kindEntry(section, INSTALL_CHART_LABEL));
	}
	entries.push({
		id: "action:settings",
		label: inSettings ? "Back to app" : "Settings",
		searchText: inSettings ? "toggle settings preferences back to app" : "toggle settings preferences",
		nodeId: null,
		action: "settings",
	});
	entries.push({
		id: "action:launcher",
		label: "Open Workspaces",
		searchText: "open workspaces launcher switch workspace",
		nodeId: null,
		action: "launcher",
	});
	return entries;
}

export function filterNavigationEntries(
	entries: PaletteNavigationEntry[],
	query: string,
): PaletteNavigationEntry[] {
	const term = query.trim().toLowerCase();
	if (!term) return entries;
	return entries.filter((entry) => entry.searchText.includes(term));
}

export const RESOURCE_RESULT_CAP = 50;
export const NAMESPACE_RESULT_CAP = 8;

export function buildNamespaceSearchIndex(namespaces: readonly string[]) {
	return namespaces.map((name) => ({ name, searchText: name.toLowerCase() }));
}

export function filterNamespaces(
	index: ReturnType<typeof buildNamespaceSearchIndex>,
	query: string,
	limit = NAMESPACE_RESULT_CAP,
): string[] {
	const term = query.trim().toLowerCase();
	const names: string[] = [];
	for (const entry of index) {
		if (names.length >= limit) break;
		if (entry.searchText.includes(term)) names.push(entry.name);
	}
	return names;
}

export function buildDedupedResourceSearchIndex(
	resourceSets: ResourceSummary[][],
): ResourceSearchEntry[] {
	const seen = new Set<string>();
	const unique: ResourceSummary[] = [];
	for (const rows of resourceSets) {
		for (const resource of rows) {
			const key = resourceKey(resource);
			if (seen.has(key)) continue;
			seen.add(key);
			unique.push(resource);
		}
	}
	return buildResourceSearchIndex(unique);
}

export function buildPaletteResourceSearchIndex(
	warmedRows: ResourceSummary[],
	argoRows: ResourceSummary[],
	cachedRows: readonly (
		readonly [unknown, Pick<ResourceScopeResult, "resources"> | undefined]
	)[],
): ResourceSearchEntry[] {
	return buildDedupedResourceSearchIndex([
		warmedRows,
		argoRows,
		...cachedRows.map(([, result]) => result?.resources ?? []),
	]);
}
