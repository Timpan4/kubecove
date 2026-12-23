import type { QueryClient, QueryKey } from "@tanstack/svelte-query";
import { createSubscriber } from "svelte/reactivity";
import { queryMatchers } from "@/lib/queryKeys";

/**
 * What the sections' own reads returned, by section. It only looks at the cache: the sections start
 * and cancel their reads, and an extra observer would keep a read alive after its section is gone.
 */
export function cachedReads<Id extends string>(cache: QueryClient, keys: () => Partial<Record<Id, QueryKey>>): <Data>(id: Id) => Data | undefined {
	const scope = $derived.by(() => {
		const entries = keys();
		const matchers = Object.values<QueryKey | undefined>(entries).flatMap((key) => key ? [queryMatchers.exact(key)] : []);
		const subscribe = createSubscriber((notify) => cache.getQueryCache().subscribe(({ type, query }) => {
			if ((type === "updated" || type === "removed") && matchers.some((matches) => matches(query))) notify();
		}));
		return { entries, subscribe };
	});
	return <Data>(id: Id) => {
		scope.subscribe();
		const key = scope.entries[id];
		return key && cache.getQueryData<Data>(key);
	};
}
