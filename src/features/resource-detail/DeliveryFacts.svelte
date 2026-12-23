<script lang="ts">
	import { ExternalLink } from "lucide-svelte";
	import { Badge, Button } from "@/components/ui/svelte";
	import type { ResourceSummary } from "@/lib/types";
	import DeliveryCopy from "./DeliveryCopy.svelte";
	import type { DeliveryFact, DeliverySection } from "./delivery-trace";
	import { compactToneBadgeClass, toneBadgeVariant } from "./detailPresentation";

	let { section, onInspect }: { section: DeliverySection; onInspect: (resource: ResourceSummary) => void } = $props();

	const badge = $derived(section.badge);
</script>

{#snippet openButton({ label, resource }: NonNullable<DeliveryFact["open"]>)}
	<Button type="button" variant="ghost" size="icon-sm" class="shrink-0" aria-label={label} title={label} onclick={() => onInspect(resource)}>
		<ExternalLink />
	</Button>
{/snippet}

<section aria-label={section.title} class="flex min-w-0 flex-col gap-1 border-t pt-3">
	<div class="flex items-start gap-2">
		<h4 class="min-w-0 wrap-anywhere font-semibold leading-6">{section.title}</h4>
		{#if badge}<Badge variant={toneBadgeVariant(badge.tone)} class={`mt-0.5 shrink-0 ${compactToneBadgeClass(badge.tone)}`}>{badge.label}</Badge>{/if}
		{#if section.open}{@render openButton(section.open)}{/if}
	</div>
	{#if section.note}<p class="break-words text-muted-foreground">{section.note}</p>{/if}
	<dl>
		{#each section.facts as fact, index (index)}
			<div class="grid gap-x-2 border-b py-1.5 last:border-b-0 @xs:grid-cols-[7rem_minmax(0,1fr)]">
				<dt class="break-words text-muted-foreground">{fact.label}</dt>
				<dd class="min-w-0">
					<div class="flex items-start gap-1">
						<span class="min-w-0 wrap-anywhere font-mono font-semibold">{fact.value}</span>
						{#if fact.copyValue}<DeliveryCopy copy={fact.copyValue} />{/if}
						{#if fact.open}{@render openButton(fact.open)}{/if}
					</div>
					{#if fact.note}
						<div class="flex items-start gap-1">
							<p class="min-w-0 break-words">{fact.note}</p>
							{#if fact.copyNote}<DeliveryCopy copy={fact.copyNote} />{/if}
						</div>
					{/if}
					{#each fact.evidence as line, lineIndex (lineIndex)}
						<p class="wrap-anywhere text-[0.6875rem] text-muted-foreground">{line}</p>
					{/each}
				</dd>
			</div>
		{/each}
	</dl>
</section>
