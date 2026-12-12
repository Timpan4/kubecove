import { useQueryClient } from "@tanstack/svelte-query";
import { createSubscriber } from "svelte/reactivity";
import { queryKeys, queryMatchers } from "@/lib/queryKeys";
import type { DiscoveredResourceKind, NamespaceSummary, ResourceScopeResult, ResourceSummary } from "@/lib/types";

export function resourceKey(group: string, plural: string): string {
	return group ? `${plural}.${group}` : plural;
}

export function resourceGroup(row: ResourceSummary): string {
	return row.group ?? (row.apiVersion?.includes("/") ? row.apiVersion.split("/")[0] ?? "" : "");
}

// Observe only reads the workspace already makes. A picker must never initiate discovery or a list.
export function targetMetadata(context: () => string, source: () => string | undefined) {
	const client = useQueryClient();
	const cluster = $derived(context());
	const scope = $derived.by(() => {
		const key = source();
		const namespaces = queryKeys.namespaces(cluster, key);
		const kinds = queryKeys.resourceKinds(cluster, key);
		const matchesNamespaces = queryMatchers.exact(namespaces);
		const matchesKinds = queryMatchers.exact(kinds);
		const lists = queryMatchers.resourceLists(cluster, key);
		const subscribe = createSubscriber((notify) => client.getQueryCache().subscribe(({ type, query }) => {
			if ((type === "updated" || type === "removed") && (matchesNamespaces(query) || matchesKinds(query) || lists(query))) notify();
		}));
		return { cluster, namespaces, kinds, lists, subscribe };
	});
	const metadata = $derived.by(() => {
		scope.subscribe();
		const namespaces = new Set<string>();
		const rows: ResourceSummary[] = [];
		const resources = new Map<string, boolean>();
		if (scope.cluster) {
			for (const ns of client.getQueryData<NamespaceSummary[]>(scope.namespaces) ?? []) namespaces.add(ns.name);
			for (const kind of client.getQueryData<DiscoveredResourceKind[]>(scope.kinds) ?? []) {
				resources.set(resourceKey(kind.group, kind.plural), kind.namespaced);
			}
			for (const [, data] of client.getQueriesData<Pick<ResourceScopeResult, "resources">>({ predicate: scope.lists })) {
				for (const row of data?.resources ?? []) {
					if (row.cluster !== scope.cluster) continue;
					if (row.namespace) namespaces.add(row.namespace);
					if (row.plural) resources.set(resourceKey(resourceGroup(row), row.plural), row.namespaced ?? !!row.namespace);
					rows.push(row);
				}
			}
		}
		return { rows, namespaces: [...namespaces].sort(), resources };
	});
	return {
		get namespaces() { return metadata.namespaces; },
		get resources() { return metadata.resources; },
		names(namespace: string, matches: (row: ResourceSummary) => boolean) {
			const names = new Set<string>();
			for (const row of metadata.rows) {
				if ((row.namespace ?? "") === namespace && matches(row)) names.add(row.name);
			}
			return [...names].sort();
		},
	};
}
