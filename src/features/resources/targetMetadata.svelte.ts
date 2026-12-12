import { useQueryClient } from "@tanstack/svelte-query";
import { createSubscriber } from "svelte/reactivity";
import { queryKeys, queryMatchers } from "@/lib/queryKeys";
import type { DiscoveredResourceKind, NamespaceSummary, ResourceScopeResult } from "@/lib/types";
import { targetCatalog } from "./targetCatalog";

export { resourceGroup, resourceKey } from "./targetCatalog";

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
		const catalog = targetCatalog(scope.cluster, client.getQueryData<DiscoveredResourceKind[]>(scope.kinds) ?? []);
		if (scope.cluster) {
			for (const ns of client.getQueryData<NamespaceSummary[]>(scope.namespaces) ?? []) catalog.namespaces.add(ns.name);
			for (const [, data] of client.getQueriesData<Pick<ResourceScopeResult, "resources">>({ predicate: scope.lists })) {
				for (const row of data?.resources ?? []) catalog.add(row);
			}
		}
		return { catalog, namespaces: [...catalog.namespaces].sort() };
	});
	return {
		get namespaces() { return metadata.namespaces; },
		get resources() { return metadata.catalog.resources; },
		get names() { return metadata.catalog.names; },
		get resourceNames() { return metadata.catalog.resourceNames; },
	};
}
