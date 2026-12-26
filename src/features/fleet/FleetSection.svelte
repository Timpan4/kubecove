<script lang="ts">
	import type { Snippet } from "svelte";

	let { name, heading = name, notes = [], actions, children }: {
		/** The name of the region. */
		name: string;
		heading?: string;
		/** What this part of the page could not read. */
		notes?: readonly string[];
		actions?: Snippet;
		children: Snippet;
	} = $props();
</script>

<section aria-label={name} class="@container flex min-w-0 flex-col gap-3 rounded-lg border bg-surface-1 p-3 text-xs shadow-sm">
	<div class="flex flex-wrap items-center justify-between gap-2">
		<h3 class="font-heading text-sm font-semibold">{heading}</h3>
		{@render actions?.()}
	</div>
	{#each notes as note (note)}
		<p class="wrap-anywhere text-muted-foreground">{note}</p>
	{/each}
	{@render children()}
</section>
