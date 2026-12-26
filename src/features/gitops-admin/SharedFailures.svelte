<script lang="ts">
	import { ChevronDown, ChevronRight, ExternalLink } from "lucide-svelte";
	import { SvelteSet } from "svelte/reactivity";
	import { STATUS_BADGE_STYLES } from "@/components/status-badge-styles";
	import { formatExactTimestamp } from "@/components/timestamp-format";
	import { Badge, Button } from "@/components/ui/svelte";
	import { deliveryObjectResource } from "@/features/resource-detail/delivery-objects";
	import type { OpenResource } from "@/lib/area-props";
	import { consumerRow, failureLabel, type FailureRow, independentRow, PROVIDERS, type ProviderFailures } from "./failures";

	let { failures, onOpenResource }: { failures: ProviderFailures; onOpenResource: OpenResource } = $props();

	/** Open causes by their stable ID, so a refresh keeps them open. */
	const open = new SvelteSet<string>();
	const name = $derived(PROVIDERS[failures.provider]);
</script>

{#snippet rows(items: FailureRow[])}
	<ul class="mt-1.5 divide-y rounded-md border">
		{#each items as item, index (index)}
			{@const resource = deliveryObjectResource(item.object)}
			{@const tone = STATUS_BADGE_STYLES[item.state === "Waiting" ? "warning" : "error"]}
			<li>
				<Button variant="ghost"
					type="button"
					disabled={!resource}
					class="h-auto justify-start whitespace-normal p-0 flex w-full min-w-0 items-start gap-2 px-2.5 py-1.5 text-left enabled:cursor-pointer enabled:hover:bg-accent/40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
					aria-label={failureLabel(item)}
					onclick={() => resource && onOpenResource(resource)}
				>
					<span class="min-w-0 flex-1">
						<span class="flex flex-wrap items-center gap-x-2 gap-y-1">
							<span class="min-w-0 wrap-anywhere font-medium">{item.name}</span>
							{#if item.state}<Badge variant={tone.variant} class={tone.className}>{item.state}</Badge>{/if}
						</span>
						{#each item.details as detail, detailIndex (detailIndex)}<span class="block wrap-anywhere text-muted-foreground">{detail}</span>{/each}
					</span>
					{#if resource}<ExternalLink class="mt-0.5 size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />{/if}
				</Button>
			</li>
		{/each}
	</ul>
{/snippet}

<section aria-label={`${name} shared failures`} class="@container flex min-w-0 flex-col gap-3 rounded-lg border border-destructive/30 bg-surface-1 px-3 py-2.5 text-xs shadow-sm">
	<h3 class="font-heading text-sm font-semibold">{name} shared failures</h3>
	{#each failures.groups as group (group.id)}
		{@const { label } = group.cause}
		{@const expanded = open.has(group.id)}
		<div role="group" aria-label={label} class="min-w-0">
			<div class="flex flex-wrap items-center gap-x-2 gap-y-1">
				<h4 class="min-w-0 wrap-anywhere text-sm font-medium">{label}</h4>
				<Badge variant="destructive">{group.affected.length} affected</Badge>
				{#if group.affected.length}<Button
					type="button"
					variant="ghost"
					size="sm"
					class="ml-auto"
					aria-expanded={expanded}
					aria-label={`${expanded ? "Hide" : "Show"} objects affected by ${label}`}
					onclick={() => void (expanded ? open.delete(group.id) : open.add(group.id))}
				>
					{#if expanded}<ChevronDown data-icon="inline-start" />{:else}<ChevronRight data-icon="inline-start" />{/if}
					{expanded ? "Hide" : "Show"} objects
				</Button>{/if}
			</div>
			<p class="wrap-anywhere">{group.message}</p>
			{#if group.hidden}<p class="wrap-anywhere text-amber-700 dark:text-amber-300">{group.hidden.message}</p>{/if}
			{#if group.since}<p class="text-muted-foreground">Since {formatExactTimestamp(group.since, "utc") ?? group.since}</p>{/if}
			{#if expanded && group.affected.length}{@render rows(group.affected.map(consumerRow))}{/if}
		</div>
	{/each}
	{#if failures.independent.length}
		<div role="group" aria-label="Independent failures" class={["min-w-0", failures.groups.length > 0 && "border-t pt-2.5"]}>
			<h4 class="text-sm font-medium">Independent failures</h4>
			<p class="text-muted-foreground">These belong to one object each and share no cause.</p>
			{@render rows(failures.independent.map(independentRow))}
		</div>
	{/if}
</section>
