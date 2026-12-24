<script lang="ts">
	import { ChevronDown } from "lucide-svelte";
	import { buttonClass, Checkbox, Label, Popover, PopoverContent, PopoverTrigger, Switch } from "@/components/ui/svelte";
	import type { LogSourceSelection, LogSourceState, LogSourcesMessage } from "@/lib/types";
	import {
		LOG_SOURCE_LABELS,
		logPodCounts,
		logPodLabel,
		logPods,
		reusedPodNames,
		setLogFollow,
		toggleLogContainer,
		toggleLogPod,
	} from "./log-sources";

	let {
		report,
		selection,
		service,
		onSelect,
		open = $bindable(false),
	}: {
		report: LogSourcesMessage;
		selection: LogSourceSelection;
		/** A Service owns no Pods, so its selector alone decides who joins. */
		service: boolean;
		onSelect: (selection: LogSourceSelection) => void;
		open?: boolean;
	} = $props();

	const reused = $derived(reusedPodNames(report.sources));
	const pods = $derived(logPods(report.sources, selection));
	const containers = $derived([...new Set(report.sources.map((source) => source.container))].toSorted());
	const present = $derived(report.sources.filter((source) => source.status !== "left"));
	const read = $derived(present.filter((source) => source.status === "streaming" || source.status === "complete").length);
	const counts = $derived(logPodCounts(report, selection));
	const countText = $derived(`${counts.selected} of ${counts.total} Pods selected`);
	const follow = $derived(selection.pods.mode === "follow");

	function sourceText(source: LogSourceState): string {
		return `${source.container}: ${LOG_SOURCE_LABELS[source.status]}`;
	}
</script>

<Popover bind:open>
	<PopoverTrigger
		type="button"
		class={buttonClass({ variant: "outline", className: "shrink-0 font-normal" })}
		aria-label="Log Pods and containers, {countText}"
		title={countText}
	>
		Pods · {counts.selected === counts.total ? counts.total : `${counts.selected} of ${counts.total}`}
		<ChevronDown data-icon="inline-end" />
	</PopoverTrigger>
	<PopoverContent align="end" class="flex w-80 flex-col gap-2.5 p-3 text-xs" data-log-sources>
		<div class="flex items-center justify-between gap-3">
			<span>
				<span class="block font-medium">Follow new Pods</span>
				<span class="block text-muted-foreground">{!follow ? "Only the selected Pods are read." : service ? "Pods that match the Service selector are read too." : "Pods that join are read too."}</span>
			</span>
			<Switch
				checked={follow}
				aria-label="Follow new Pods"
				onCheckedChange={(checked) => onSelect(setLogFollow(selection, report.sources, checked))}
			/>
		</div>
		{#if containers.length > 1}
			<div class="flex flex-col gap-1.5" role="group" aria-label="Log containers">
				<span class="text-muted-foreground">Containers</span>
				{#each containers as name (name)}
					<Label class="flex min-w-0 items-center gap-2 text-xs font-normal">
						<Checkbox
							checked={!selection.excludedContainers.includes(name)}
							aria-label="Include container {name}"
							onCheckedChange={() => onSelect(toggleLogContainer(selection, name))}
						/>
						<span class="truncate" title={name}>{name}</span>
					</Label>
				{/each}
			</div>
		{/if}
		<div class="flex min-h-0 flex-col gap-1.5" role="group" aria-label="Log Pods">
			<div class="flex flex-wrap justify-between gap-x-3 text-muted-foreground">
				<span>Pods</span>
				<span data-log-coverage>{read} of {present.length + report.unlisted} containers read</span>
			</div>
			<div class="flex max-h-64 flex-col gap-2 overflow-auto">
				{#each pods as pod (`${pod.name}/${pod.uid}`)}
					{@const label = logPodLabel(pod.name, pod.uid, reused)}
					<div data-log-pod={label} class="flex min-w-0 flex-col gap-0.5">
						<Label class="flex min-w-0 items-center gap-2 text-xs font-normal">
							<Checkbox
								checked={pod.included && !pod.left}
								disabled={pod.left || !pod.uid}
								aria-label="Include Pod {label}"
								onCheckedChange={() => onSelect(toggleLogPod(selection, pod.uid))}
							/>
							<span class="truncate" title={pod.uid ? `${pod.name} · UID ${pod.uid}` : pod.name}>{label}</span>
						</Label>
						{#each pod.sources as source (source.container)}
							<span data-log-source-state class="pl-6 text-muted-foreground [overflow-wrap:anywhere]">{sourceText(source)}</span>
							{#if source.message}<span class="pl-6 text-muted-foreground/80 [overflow-wrap:anywhere]">{source.message}</span>{/if}
						{/each}
					</div>
				{/each}
				{#if pods.length === 0}<span class="text-muted-foreground">No matching Pods</span>{/if}
			</div>
		</div>
	</PopoverContent>
</Popover>
