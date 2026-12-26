<script lang="ts">
	import { ChevronRight } from "lucide-svelte";
	import { SvelteSet } from "svelte/reactivity";
	import AreaSection from "@/components/AreaSection.svelte";
	import { Button } from "@/components/ui/svelte";
	import type { ManifestProjectInspection, ManifestProjectObject } from "@/lib/manifest-projects-types";
	import { INCOMPLETE_NOTICE, OFFLINE_NOTICE, objectName } from "./manifest-model";
	import OriginLink from "./OriginLink.svelte";

	let { inspection, compareBlocked, onCompare }: {
		inspection: ManifestProjectInspection;
		/** Why no object can be compared with the cluster now. */
		compareBlocked: string | null;
		onCompare: (object: ManifestProjectObject) => void;
	} = $props();

	const PAGE = 100;
	let shown = $state(PAGE);
	const open = new SvelteSet<number>();
</script>

<AreaSection title="Rendered objects">
	<p class="text-muted-foreground">{OFFLINE_NOTICE}</p>
	{#if !inspection.complete}
		<p role="status" class="rounded-md border border-amber-500/35 bg-amber-500/5 p-2">{INCOMPLETE_NOTICE}</p>
	{/if}
	{#if inspection.objects.length === 0}
		<p class="text-muted-foreground">{inspection.selected?.kind === "helmChart" ? "Chart templates are not rendered here." : "This entry renders no objects."}</p>
	{:else}
		{#if compareBlocked}<p class="text-muted-foreground">Compare with cluster is off. {compareBlocked}</p>{/if}
		<ul class="flex flex-col divide-y">
			{#each inspection.objects.slice(0, shown) as item, index (index)}
				{@const name = objectName(item.object)}
				<li class="min-w-0 py-1.5" aria-label={name}>
					<div class="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
						<Button type="button" variant="ghost" size="icon-sm" aria-label={`YAML of ${name}`} aria-expanded={open.has(index)}
							onclick={() => { if (!open.delete(index)) open.add(index); }}><ChevronRight class={open.has(index) ? "rotate-90" : ""} /></Button>
						<span class="min-w-0 flex-1 basis-48 font-medium wrap-anywhere">{name}</span>
						<OriginLink origin={item.origin} />
						<Button type="button" variant="outline" size="sm" disabled={compareBlocked !== null} onclick={() => onCompare(item)}>Compare with cluster</Button>
					</div>
					{#if open.has(index)}
						{#if item.redacted}<p class="mt-1 text-muted-foreground">Secret values are hidden.</p>{/if}
						<!-- svelte-ignore a11y_no_noninteractive_tabindex -- A long manifest scrolls, so the keyboard has to reach it. -->
						<pre tabindex="0" class="mt-1 max-h-[40vh] overflow-auto rounded-md border bg-muted/15 p-3 font-mono leading-5" aria-label={`Rendered YAML of ${name}`}>{item.yaml}</pre>
					{/if}
				</li>
			{/each}
		</ul>
		{#if inspection.objects.length > shown}
			<Button type="button" variant="outline" size="sm" class="self-start" onclick={() => (shown += PAGE)}>Show more ({inspection.objects.length - shown})</Button>
		{/if}
	{/if}
</AreaSection>
