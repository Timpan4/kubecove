<script lang="ts">
	let { lines }: { lines: string[] } = $props();
</script>

{#if lines.length}
	<div class="space-y-1 border-t pt-2 text-muted-foreground">
		{#each lines as line, index (index)}<p class="wrap-anywhere">{line}</p>{/each}
	</div>
{/if}
