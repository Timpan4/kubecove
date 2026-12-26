<script lang="ts">
	import StatusIndicator from "./design/StatusIndicator.svelte";
	import PartialEvidence from "./design/PartialEvidence.svelte";
	import { tick } from "svelte";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import type { HealthAssessment } from "@/lib/types";
	import {
		healthSourceLabel,
		healthSourceSummary,
		healthStateLabel,
	} from "@/lib/resource-health";
	import { Badge, Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/svelte";

	let {
		assessment,
		loading = false,
		details = false,
		compact = false,
		rawStatuses = [],
	}: { assessment?: HealthAssessment | null; loading?: boolean; details?: boolean; compact?: boolean; rawStatuses?: string[] } = $props();

	const healthState = $derived(assessment?.state);
	const triggerId = $props.id();
	let tooltipReady = $state(false);
	async function activateTooltip(focused: boolean) {
		tooltipReady = true;
		await tick();
		if (focused) document.getElementById(triggerId)?.focus({ preventScroll: true });
	}
	const pending = loadingDelay(() => loading);
	const label = $derived(
		pending.shown
			? "Loading"
			: assessment
				? healthStateLabel(assessment.state)
				: pending.active
					? ""
					: "Assessment unavailable",
	);
	const source = $derived(
		pending.shown
			? "Assessment pending"
			: assessment
				? healthSourceSummary(assessment)
				: pending.active
					? ""
					: "Backend contract missing",
	);
	const indicatorState = $derived(pending.shown ? "pending" : healthState ?? "unknown");

	function raw<Value>(value: Value): string {
		return isString(value) ? value : (JSON.stringify(value) ?? String(value));
	}

	function isString<Value>(value: Value): value is Value & string {
		return String(value) === value;
	}
</script>

<div class="flex min-w-0 flex-wrap items-center gap-1.5">
	{#if compact}
		{#if tooltipReady}
		<Tooltip>
			<TooltipTrigger id={triggerId} type="button" class="rounded-full focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50">
				{#if label}<StatusIndicator state={indicatorState} {label} />{/if}
			</TooltipTrigger>
			<TooltipContent class="max-w-sm flex-col items-stretch rounded-lg border border-border bg-surface-2 p-3 text-popover-foreground shadow-xl">
				<div class="grid gap-3 text-xs">
					<div>
						<p class="font-medium text-sm">{label}</p>
						<p class="mt-1 text-muted-foreground">{source}</p>
					</div>
					{#if rawStatuses.length > 0}
						<div class="flex flex-wrap gap-2 border-t border-border pt-3">
							{#each rawStatuses as status}
								<Badge variant="outline" class="whitespace-normal break-words">{status}</Badge>
							{/each}
						</div>
					{/if}
				</div>
			</TooltipContent>
		</Tooltip>
		{:else}
			<button id={triggerId} type="button" class="rounded-full focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
				onpointerenter={() => void activateTooltip(false)} onfocus={() => void activateTooltip(true)}>
				{#if label}<StatusIndicator state={indicatorState} {label} />{/if}
			</button>
		{/if}
	{:else}
		{#if label}<StatusIndicator state={indicatorState} {label} />{/if}
		<span class="truncate text-[0.6875rem] text-muted-foreground" title={source}>Source: {source}</span>
	{/if}
	{#if assessment?.completeness === "partial"}
		<PartialEvidence />
	{/if}
</div>

{#if details && assessment}
	<details class="rounded-md border bg-surface-2 p-2 text-xs">
		<summary class="cursor-pointer font-medium">Health evidence</summary>
		<ul class="mt-2 grid gap-1.5 text-muted-foreground">
			{#each assessment.evidence as evidence}
				<li>
					<span class="font-medium text-foreground">{healthSourceLabel(evidence.source)}</span>:
					{raw(evidence.raw)} — {evidence.reason}{evidence.current ? "" : " (historical)"}
				</li>
			{/each}
		</ul>
	</details>
{/if}
