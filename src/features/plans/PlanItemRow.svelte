<script lang="ts">
	import { ChevronRight } from "lucide-svelte";
	import { Badge, Button } from "@/components/ui/svelte";
	import { STATUS_BADGE_STYLES } from "@/components/status-badge-styles";
	import { buildCompactUnifiedDiff, diffLineClassName } from "@/features/resource-detail/yamlTabDiff";
	import type { PlanItem } from "@/lib/plans-types";
	import { itemDiff, itemNotes, itemTitle, REVIEW_STATES } from "./plan-model";

	let { item }: { item: PlanItem } = $props();

	let diffOpen = $state(false);
	const title = $derived(itemTitle(item));
	const reviewed = $derived(REVIEW_STATES[item.review]);
	const badge = $derived(STATUS_BADGE_STYLES[reviewed.tone]);
	const notes = $derived(itemNotes(item));
	const diff = $derived(itemDiff(item));
	const lines = $derived(diff && diffOpen ? buildCompactUnifiedDiff(diff.before, diff.after) : []);
</script>

<li class="min-w-0 py-2.5 text-xs" aria-label={title}>
	<div class="flex flex-wrap items-start justify-between gap-2">
		<span class="min-w-0 flex-1 wrap-anywhere text-sm font-medium" data-plan-item-title>{title}</span>
		<Badge variant={badge.variant} class={badge.className}>{reviewed.label}</Badge>
	</div>
	<p class="mt-1 wrap-anywhere text-muted-foreground">{item.effect}</p>
	{#if notes.length}
		<ul class="mt-1 flex flex-col gap-0.5" data-plan-item-notes>
			{#each notes as note, index (index)}<li class="wrap-anywhere">{note}</li>{/each}
		</ul>
	{/if}
	{#if diff}
		<Button type="button" variant="ghost" size="sm" class="mt-1 -ml-2" aria-expanded={diffOpen} aria-label={`Changes of ${title}`} onclick={() => (diffOpen = !diffOpen)}>
			<ChevronRight class={diffOpen ? "rotate-90" : ""} data-icon="inline-start" aria-hidden="true" />Changes
		</Button>
		{#if diffOpen}
			<!-- svelte-ignore a11y_no_noninteractive_tabindex -- A long diff scrolls, so the keyboard has to reach it. -->
			<pre tabindex="0" class="mt-1 max-h-[40vh] overflow-auto rounded-md border bg-muted/15 p-3 font-mono text-xs leading-5" aria-label={`Diff of ${title}`}>{#each lines as line, index (index)}<span class={diffLineClassName(line.type)}>{line.text}{"\n"}</span>{/each}</pre>
		{/if}
	{/if}
</li>
