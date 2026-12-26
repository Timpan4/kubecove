<script lang="ts">
	import type { Snippet } from "svelte";

	let { title, lines, tone = "plain", note, class: className = "", children }: {
		title: string;
		lines?: readonly string[];
		tone?: "plain" | "warning";
		/** Something about the list that is not one of its lines. */
		note?: string;
		class?: string;
		/** List items, instead of `lines`. */
		children?: Snippet;
	} = $props();
</script>

{#if children || lines?.length}
	<div role="group" aria-label={title} class={["min-w-0 rounded-md border p-3 text-xs", tone === "warning" ? "border-amber-500/35 bg-amber-500/5" : "bg-background/50", className]}>
		<h3 class="font-semibold">{title}</h3>
		<ul class="mt-1.5 flex flex-col gap-1">
			{#if children}{@render children()}
			{:else}{#each lines ?? [] as line, index (index)}<li class="wrap-anywhere">{line}</li>{/each}{/if}
		</ul>
		{#if note}<p class="mt-1.5 text-amber-700 dark:text-amber-300">{note}</p>{/if}
	</div>
{/if}
