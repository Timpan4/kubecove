<script lang="ts">
	import type { FleetGap } from "@/lib/fleet-types";

	let { gaps }: { gaps: readonly FleetGap[] } = $props();
</script>

{#if gaps.length > 0}
	<div class="rounded-md border border-amber-500/35 bg-amber-500/5 p-2">
		<p aria-hidden="true" class="mb-1 font-medium text-amber-700 dark:text-amber-300">Unavailable reads</p>
		<ul aria-label="Unavailable reads" class="flex flex-col gap-1">
			{#each gaps as gap, index (index)}<li class="wrap-anywhere">{gap.message}</li>{/each}
		</ul>
	</div>
{/if}
