<script lang="ts">
	import type { Snippet } from "svelte";

	let { title, note, caution = false, children }: {
		title: string;
		/** What this section does not tell. */
		note?: string;
		caution?: boolean;
		children: Snippet;
	} = $props();
</script>

<div role="group" aria-label={title} class={["min-w-0 rounded-md border p-3 text-xs", caution ? "border-amber-500/35 bg-amber-500/5" : "bg-background/70"]}>
	<h3 class="mb-1.5 font-semibold text-muted-foreground">{title}</h3>
	{@render children()}
	{#if note}<p class="mt-1.5 text-muted-foreground">{note}</p>{/if}
</div>
