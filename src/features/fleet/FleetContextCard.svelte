<script lang="ts">
	import { Tag } from "lucide-svelte";
	import { formatExactTimestamp } from "@/components/timestamp-format";
	import { Badge, Button, Spinner } from "@/components/ui/svelte";
	import { compareFleet } from "@/lib/fleet-compare";
	import type { FleetContextLabels, FleetContextReport } from "@/lib/fleet-types";
	import { settingsStore } from "@/lib/settings-store";
	import { comparisonLine, contextFacts, type FleetContextRead } from "./fleet-model";
	import FleetFacts from "./FleetFacts.svelte";
	import FleetGaps from "./FleetGaps.svelte";

	let { read, labels, baseline, onEditLabels }: {
		read: FleetContextRead;
		labels: FleetContextLabels;
		/** The report the user compares with. */
		baseline: FleetContextReport | undefined;
		onEditLabels: () => void;
	} = $props();

	const base = $props.id();
	const differences = $derived(
		baseline && read.state === "read" && baseline.cluster !== read.context ? compareFleet(baseline, read.report) : [],
	);
</script>

<div role="group" aria-label={`Context ${read.context}`} aria-busy={read.state === "reading"} class="flex h-full min-w-0 flex-col gap-2 rounded-md border bg-background/70 p-3">
	<div class="flex flex-wrap items-center justify-between gap-x-2">
		<h4 class="min-w-0 flex-1 text-sm font-semibold wrap-anywhere">{read.context}</h4>
		{#if baseline?.cluster === read.context}<Badge variant="outline">Baseline</Badge>{/if}
		<Button type="button" variant="ghost" size="sm" aria-label={`Edit labels of ${read.context}`} onclick={onEditLabels}>
			<Tag data-icon="inline-start" />Labels
		</Button>
	</div>
	{#if read.state === "reading"}
		<div class="flex items-center gap-2 text-muted-foreground"><Spinner /><p class="wrap-anywhere">Reading {read.context}</p></div>
	{:else if read.state === "failed"}
		<p role="alert" class="rounded-md border border-destructive/30 bg-destructive/5 p-2 wrap-anywhere">{read.message}</p>
	{:else}
		{@const { report } = read}
		<FleetFacts facts={contextFacts(report, labels, read.readingTlsSecrets)} />
		<FleetGaps gaps={report.gaps} />
		{#if baseline && differences.length > 0}
			<div>
				<p id={`${base}-comparison`} class="mb-1 font-medium text-muted-foreground wrap-anywhere">Compared with {baseline.cluster}</p>
				<ul aria-labelledby={`${base}-comparison`} class="flex flex-col gap-1">
					{#each differences as row (`${row.topic}:${row.label}`)}
						<li class={["wrap-anywhere", (row.state === "same" || row.state === "unknown") && "text-muted-foreground"]}>{comparisonLine(row, baseline, report)}</li>
					{/each}
				</ul>
			</div>
		{/if}
		<p class="mt-auto text-muted-foreground tabular-nums">{read.refreshing ? "Reading again. Last read" : "Read"} {formatExactTimestamp(report.readAt, $settingsStore.timestampTimezone, "second")}</p>
	{/if}
</div>
