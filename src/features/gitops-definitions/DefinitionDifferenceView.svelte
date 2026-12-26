<script lang="ts">
	import { Badge } from "@/components/ui/svelte";
	import { buildCompactUnifiedDiff, diffLineClassName } from "@/features/resource-detail/yamlTabDiff";
	import type { DefinitionDifference, DefinitionPreview } from "@/lib/gitops-definitions-types";
	import { BASES, objectTitle, shownDifference } from "./definition-model";

	let { difference, preview }: { difference: DefinitionDifference; preview: DefinitionPreview } = $props();

	const title = $derived(objectTitle(difference.object));
	const basis = $derived(BASES[difference.basis]);
	const shown = $derived(shownDifference(difference, preview));
	const lines = $derived(shown.kind === "patch" ? buildCompactUnifiedDiff(shown.before, shown.after).filter(({ type }) => type !== "header" && type !== "empty") : []);
</script>

<div role="group" aria-label={`Difference for ${title}`} class="min-w-0 rounded-md border bg-background/50 p-3 text-xs">
	<div class="flex flex-wrap items-center gap-2">
		<h4 class="min-w-0 flex-1 wrap-anywhere font-medium">{title}</h4>
		<Badge variant="outline">{basis.label}</Badge>
	</div>
	{#if shown.kind === "patch"}<p class="mt-1 text-muted-foreground">{basis.meaning}</p>{/if}
	{#if shown.kind === "withheld"}
		<p class="mt-2 wrap-anywhere rounded-md border border-amber-500/35 bg-amber-500/5 p-2">{shown.reason}</p>
	{:else}
		{#if shown.incomplete}
			<p class="mt-2 rounded-md border border-amber-500/35 bg-amber-500/5 p-2">Some inputs of this object were not compared, so this is not the exact change.</p>
		{/if}
		{#if lines.length}
			<!-- svelte-ignore a11y_no_noninteractive_tabindex -- A long diff scrolls, so the keyboard has to reach it. -->
			<pre tabindex="0" aria-label={`Diff of ${title}`} class="mt-2 max-h-[40vh] overflow-auto rounded-md border bg-muted/15 p-3 font-mono text-xs leading-5">{#each lines as line, index (index)}<span class={diffLineClassName(line.type)}>{line.text}{"\n"}</span>{/each}</pre>
		{:else}
			<p class="mt-2 text-muted-foreground">Both sides are the same.</p>
		{/if}
	{/if}
</div>
