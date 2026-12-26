<script lang="ts">
	import type { FleetFact } from "./fleet-model";

	let { facts }: { facts: readonly FleetFact[] } = $props();
</script>

<dl>
	{#each facts as fact (fact.label)}
		<div class="grid grid-cols-[minmax(6rem,2fr)_minmax(0,3fr)] gap-2 border-b py-1.5 last:border-b-0">
			<dt class="wrap-anywhere text-muted-foreground">{fact.label}</dt>
			<dd class="wrap-anywhere font-medium tabular-nums">{fact.value}</dd>
		</div>
	{/each}
</dl>
