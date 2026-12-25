<script lang="ts" generics="Item extends { id: string }">
	import { ChevronRight } from "lucide-svelte";
	import type { Snippet } from "svelte";
	import { Button } from "@/components/ui/svelte";
	import { arrangeObjects, unchangedLabel } from "./helm-operations-model";

	let { items, isUnchanged, row }: { items: readonly Item[]; isUnchanged: (item: Item) => boolean; row: Snippet<[Item]> } = $props();

	let open = $state(false);
	const arranged = $derived(arrangeObjects(items, isUnchanged));
</script>

{#if arranged.shown.length}
	<ol class="divide-y">{#each arranged.shown as item (item.id)}{@render row(item)}{/each}</ol>
{/if}
{#if arranged.unchanged.length}
	<Button type="button" variant="ghost" size="sm" class="-ml-2" aria-expanded={open} onclick={() => (open = !open)}>
		<ChevronRight class={open ? "rotate-90" : ""} data-icon="inline-start" aria-hidden="true" />{unchangedLabel(arranged.unchanged.length, open)}
	</Button>
	{#if open}<ol class="divide-y">{#each arranged.unchanged as item (item.id)}{@render row(item)}{/each}</ol>{/if}
{/if}
