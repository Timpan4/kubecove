<script lang="ts">
	import type { Line } from "./helm-operations-model";

	let { lines }: { lines: readonly Line[] } = $props();
</script>

<dl>
	{#each lines as line (line.label)}
		<div class="grid grid-cols-[minmax(6rem,2fr)_minmax(0,3fr)] gap-2 border-b py-1.5 last:border-b-0">
			<dt class="wrap-anywhere text-muted-foreground">{line.label}</dt>
			<dd class="whitespace-pre-wrap wrap-anywhere font-semibold">{line.value}</dd>
		</div>
	{/each}
</dl>
