<script lang="ts">
	import { STATUS_BADGE_STYLES } from "@/components/status-badge-styles";
	import { Badge, Button } from "@/components/ui/svelte";
	import type { DeliveryObjectRef } from "@/lib/delivery-types";
	import { type FleetRow, rowLabel } from "./fleet-model";

	/** A list can hold the findings of many contexts. */
	const STEP = 100;

	let { rows, onOpen }: { rows: readonly FleetRow[]; onOpen: (object: DeliveryObjectRef) => void } = $props();
	let limit = $state(STEP);
	const hidden = $derived(Math.max(0, rows.length - limit));
</script>

<ul class="divide-y overflow-hidden rounded-md border">
	{#each rows.slice(0, limit) as row (row.key)}
		{@const tone = STATUS_BADGE_STYLES[row.tone]}
		{@const { kind, namespace, name, cluster } = row.object}
		<li>
			<Button variant="ghost"
				type="button"
				class="h-auto justify-start whitespace-normal p-0 block w-full cursor-pointer px-3 py-2 text-left text-xs hover:bg-accent/40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
				aria-label={rowLabel(row)}
				onclick={() => onOpen(row.object)}
			>
				<span class="flex flex-wrap items-center gap-x-2 gap-y-1">
					<Badge variant={tone.variant} class={tone.className}>{row.state}</Badge>
					<span class="min-w-0 text-sm font-medium wrap-anywhere">{name}</span>
					<span class="min-w-0 text-muted-foreground wrap-anywhere">{kind}{namespace ? ` in ${namespace}` : ""}</span>
					<span class="min-w-0 rounded border px-1.5 py-0.5 font-medium wrap-anywhere">{cluster}</span>
				</span>
				<span class="mt-1 block wrap-anywhere">{row.details.join(" · ")}</span>
			</Button>
		</li>
	{/each}
</ul>
{#if hidden > 0}
	<Button type="button" variant="outline" size="sm" class="self-start" onclick={() => (limit += STEP)}>Show {Math.min(hidden, STEP)} more of {hidden}</Button>
{/if}
