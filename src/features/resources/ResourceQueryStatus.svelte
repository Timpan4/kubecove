<script lang="ts">
	import { X } from "lucide-svelte";
	import { tick } from "svelte";
	import { Button } from "@/components/ui/svelte";
	import { focusWasLost } from "./table-return";
	import { removeQueryTerm, type ResourceQuery, termText } from "./resourceQuery";

	let { query, hints, errorId, searchId, search = $bindable() }: {
		query: ResourceQuery;
		hints: readonly string[];
		errorId: string;
		searchId: string;
		search: string;
	} = $props();
	let filters = $state<HTMLDivElement>();

	async function remove(position: number) {
		search = removeQueryTerm(search, position);
		await tick();
		// The next filter takes the removed one's button. After the last one, focus goes to the filter before it.
		if (focusWasLost(document.activeElement)) (filters?.querySelector<HTMLElement>("button:last-of-type") ?? document.getElementById(searchId))?.focus();
	}
</script>

{#if query.error}
	<p id={errorId} role="alert" class="mt-2 text-xs text-red-700 dark:text-red-300">{query.error} No resources are shown until the filter is fixed.</p>
{:else if query.terms.length}
	<div bind:this={filters} role="group" aria-label="Local filters" class="mt-2 flex min-w-0 flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
		<span title="These filter the rows that were already read. They do not change what is read from the cluster.">Local filters</span>
		{#each query.terms as term, position (position)}
			<Button
				type="button" variant="outline" size="xs" class="max-w-64 font-mono"
				aria-label={`Remove filter ${termText(term)}`}
				onclick={() => void remove(position)}
			>
				<span class="truncate">{termText(term)}</span><X data-icon="inline-end" />
			</Button>
		{/each}
	</div>
	{#if hints.length}
		<ul role="status" class="mt-1 text-xs text-amber-700 dark:text-amber-300">
			{#each hints as hint (hint)}<li>{hint}</li>{/each}
		</ul>
	{/if}
{/if}
