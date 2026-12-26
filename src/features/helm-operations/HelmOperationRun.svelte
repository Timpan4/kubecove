<script lang="ts">
	import { Badge, Button, Spinner } from "@/components/ui/svelte";
	import { STATUS_BADGE_STYLES } from "@/components/status-badge-styles";
	import TimestampText from "@/components/TimestampText.svelte";
	import EffectRow from "./EffectRow.svelte";
	import ObjectList from "./ObjectList.svelte";
	import OperationFooter from "./OperationFooter.svelte";
	import OperationSection from "./OperationSection.svelte";
	import { hookTitle, isActiveRun, lostRun, objectTitle, OUTCOME_STATES, recordLine, runStatus } from "./helm-operations-model";
	import type { HelmOperationView } from "./helm-operation-session";

	let { view, dialog, closeLabel, onStop, onCheck, onClose, onOpenRelease }: {
		view: HelmOperationView;
		dialog: boolean;
		/** What leaving a finished run is called here. */
		closeLabel: string;
		onStop: () => void;
		onCheck: () => void;
		onClose: () => void;
		onOpenRelease?: () => void;
	} = $props();

	const lost = $derived(view.phase === "lost");
	const run = $derived(view.run && lost ? lostRun(view.run) : view.run);
	const active = $derived(!lost && run !== null && isActiveRun(run));
	const status = $derived(run && runStatus(run, lost));
	const record = $derived(run && recordLine(run.record));
	const stopping = $derived(view.stopping || run?.state === "stopping");
	const unconfirmed = $derived(run !== null && [run.record, ...run.items, ...run.hooks, ...run.crds].some(({ state }) => state === "unconfirmed"));
</script>

{#if run && status && record}
	{@const badge = STATUS_BADGE_STYLES[status.tone]}
	<p class="wrap-anywhere font-mono text-xs">Context: {run.target.clusterContext}</p>
	<div role="status" class="flex flex-wrap items-center gap-2 text-xs">
		<Badge variant={badge.variant} class={badge.className}>{status.label}</Badge>
		{#if active && !view.paused}<Spinner class="size-3.5" />{/if}
		<span class="min-w-0 flex-1 basis-60 wrap-anywhere">{status.message}</span>
	</div>
	<p class="text-xs text-muted-foreground">Started <TimestampText value={run.startedAt} precision="second" />{#if run.finishedAt}, ended <TimestampText value={run.finishedAt} precision="second" />{/if}</p>
	<OperationSection title="Release record">
		<ul><EffectRow title={record.title} outcome={record} notes={[run.record.message]} /></ul>
	</OperationSection>
	{#if run.crds.length}
		<OperationSection title="CRDs">
			<ol class="divide-y">{#each run.crds as crd (crd.id)}<EffectRow title={crd.name} outcome={OUTCOME_STATES[crd.state]} notes={[crd.message]} />{/each}</ol>
		</OperationSection>
	{/if}
	{#if run.hooks.length}
		<OperationSection title="Hooks">
			<ol class="divide-y">{#each run.hooks as hook (`${hook.event}:${hook.id}`)}<EffectRow title={hookTitle(hook)} outcome={OUTCOME_STATES[hook.state]} notes={[hook.message]} />{/each}</ol>
		</OperationSection>
	{/if}
	{#if run.items.length}
		<OperationSection title="Objects">
			<ObjectList items={run.items} isUnchanged={({ state }) => state === "unchanged"}>
				{#snippet row(item)}<EffectRow title={objectTitle(item.target)} outcome={OUTCOME_STATES[item.state]} notes={[item.message]} />{/snippet}
			</ObjectList>
		</OperationSection>
	{/if}
	<OperationFooter {dialog}>
		{#if view.error}
			<p role="alert" class="wrap-anywhere rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">{view.error}</p>
		{/if}
		{#if unconfirmed}<p class="text-xs">An unconfirmed step may or may not have happened. KubeCove does not send it again.</p>{/if}
		<div class="flex flex-wrap items-center justify-end gap-2">
			{#if active}<Button type="button" variant="outline" disabled={stopping} onclick={onStop}>{stopping ? "Stopping" : "Stop"}</Button>{/if}
			{#if view.paused}<Button type="button" variant="outline" onclick={onCheck}>Check again</Button>{/if}
			{#if active}{#if dialog}<Button type="button" onclick={onClose}>Hide</Button>{/if}
			{:else}
				<Button type="button" variant={onOpenRelease ? "outline" : "default"} onclick={onClose}>{closeLabel}</Button>
				{#if onOpenRelease}<Button type="button" onclick={onOpenRelease}>Open release</Button>{/if}
			{/if}
		</div>
	</OperationFooter>
{/if}
