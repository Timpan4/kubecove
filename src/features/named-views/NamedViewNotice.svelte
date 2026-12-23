<script lang="ts">
	import { Bookmark, TriangleAlert } from "lucide-svelte";

	import { Button } from "@/components/ui/svelte";

	let { name, notices, changed, onRestore }: { name: string; notices: string[]; changed: boolean; onRestore: () => void } = $props();
</script>

<section
	aria-label="Named view"
	class={`shrink-0 rounded-md border px-3 py-2 text-xs ${notices.length ? "border-amber-500/30 text-amber-700 dark:text-amber-300" : "text-muted-foreground"}`}
>
	<div class="flex min-w-0 items-center gap-2">
		{#if notices.length}<TriangleAlert class="size-3.5 shrink-0" aria-hidden="true" />{:else}<Bookmark class="size-3.5 shrink-0" aria-hidden="true" />{/if}
		<span role="status" class="flex min-w-0">
			<span class="truncate">Opened from view "{name}"</span>
			{#if changed}<span class="shrink-0 whitespace-pre">{" · modified"}</span>{/if}
		</span>
		{#if changed}<Button type="button" size="sm" variant="outline" class="-my-1" onclick={onRestore}>Restore view</Button>{/if}
	</div>
	<div role="status">
		{#if notices.length}
			<ul class="mt-1 list-inside list-disc">
				{#each notices as notice, index (index)}<li>{notice}</li>{/each}
			</ul>
		{/if}
	</div>
</section>
