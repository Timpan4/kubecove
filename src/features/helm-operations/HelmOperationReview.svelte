<script lang="ts">
	import { Button } from "@/components/ui/svelte";
	import type { HelmTemplateLookup } from "@/lib/helm-operations-types";
	import type { PlanItem } from "@/lib/plans-types";
	import EffectRow from "./EffectRow.svelte";
	import ObjectList from "./ObjectList.svelte";
	import OperationFooter from "./OperationFooter.svelte";
	import OperationLines from "./OperationLines.svelte";
	import OperationSection from "./OperationSection.svelte";
	import { chartLines, CRD_STATES, hookTitle, itemChange, objectTitle, OPERATION_TEXT, valueText } from "./helm-operations-model";
	import type { HelmOperationView } from "./helm-operation-session";

	let { view, dialog, onConfirm, onChange, onReviewAgain, onCheck, onClose }: {
		view: HelmOperationView;
		dialog: boolean;
		onConfirm: () => void;
		/** Back to the form, which keeps its input. */
		onChange: () => void;
		onReviewAgain: () => void;
		onCheck: () => void;
		onClose?: () => void;
	} = $props();

	const preview = $derived(view.preview);
	const busy = $derived(view.phase === "starting");
	const confirmable = $derived(preview?.reviewId !== undefined && (view.phase === "ready" || busy));
	const chart = $derived(preview ? chartLines(preview) : []);
	const missing = $derived((preview?.missingDependencies ?? []).map(({ name, version, repository }) => [name, version, repository && `from ${repository}`].filter(Boolean).join(" ")));

	/** A missing side counts as empty only for a create or a delete. */
	function diffOf({ operation, beforeYaml, afterYaml }: PlanItem) {
		if (beforeYaml === undefined && afterYaml === undefined) return undefined;
		if (beforeYaml === undefined && operation !== "create") return undefined;
		if (afterYaml === undefined && operation !== "delete") return undefined;
		return { before: beforeYaml ?? "", after: afterYaml ?? "" };
	}
	const itemNotes = ({ reason, managedBy, partialReason, notices }: PlanItem) => [
		reason,
		managedBy && `Managed by ${objectTitle(managedBy)}.`,
		partialReason && `This preview is not complete. ${partialReason}`,
		...notices,
	];
	const lookupTitle = ({ kind, namespace, name }: HelmTemplateLookup) =>
		name === undefined ? `All ${kind} objects${namespace ? ` in ${namespace}` : ""}` : `${kind} ${namespace ? `${namespace}/` : ""}${name}`;
</script>

{#if preview}
	<p class="wrap-anywhere font-mono text-xs">Context: {preview.target.clusterContext}</p>
	{#if preview.notices.length}
		<ul class="flex flex-col gap-1 rounded-md border border-amber-500/35 bg-amber-500/5 p-3 text-xs" aria-label="Review notices">
			{#each preview.notices as notice, index (index)}<li class="wrap-anywhere">{notice}</li>{/each}
		</ul>
	{/if}
	{#if preview.owners.length || preview.ownersGap}
		<OperationSection title="Managed by" caution note={preview.ownersGap && `Another owner is possible. ${preview.ownersGap}`}>
			{#if preview.owners.length}
				<OperationLines lines={preview.owners.map(({ object, message }) => ({ label: objectTitle(object), value: message }))} />
				{#each preview.owners as owner, index (index)}<p class="mt-1.5 wrap-anywhere">For a lasting change, edit {owner.durableSource}</p>{/each}
			{/if}
		</OperationSection>
	{/if}
	{#if chart.length || missing.length}
		<OperationSection title="Chart">
			<OperationLines lines={chart} />
			{#if missing.length}<p class="mt-1.5 wrap-anywhere">Missing dependencies: {missing.join(", ")}</p>{/if}
		</OperationSection>
	{/if}
	{#if preview.operation !== "uninstall"}
		<OperationSection title="Values">
			{#if preview.values.length}<OperationLines lines={preview.values.map((change) => ({ label: change.path, value: valueText(change) }))} />
			{:else}<p>No supplied value changes.</p>{/if}
		</OperationSection>
	{/if}
	{#if preview.items.length || confirmable}
		<OperationSection title="Objects">
			{#if preview.items.length}
				<ObjectList items={preview.items} isUnchanged={({ review }) => review === "unchanged"}>
					{#snippet row(item)}<EffectRow title={objectTitle(item.target)} outcome={itemChange(item)} notes={itemNotes(item)} diff={diffOf(item)} />{/snippet}
				</ObjectList>
			{:else}<p>The release manifest has no objects.</p>{/if}
		</OperationSection>
	{/if}
	{#if preview.hooks.length}
		<OperationSection title="Hooks" caution note="The object list does not predict what a hook does.">
			<ol class="divide-y">
				{#each preview.hooks as hook (`${hook.event}:${hook.id}`)}
					<EffectRow title={hookTitle(hook)} outcome={hook.blockedReason ? { label: "Blocked", tone: "error" } : undefined}
						notes={[hook.blockedReason, hook.effect, hook.cleanup]} manifest={hook.manifestYaml} />
				{/each}
			</ol>
		</OperationSection>
	{/if}
	{#if preview.crds.length}
		<OperationSection title="CRDs" note="The object list does not predict what a CRD change does.">
			<ol class="divide-y">
				{#each preview.crds as crd (crd.id)}<EffectRow title={crd.name} outcome={CRD_STATES[crd.state]} notes={[crd.effect]} />{/each}
			</ol>
		</OperationSection>
	{/if}
	{#if preview.lookups.length}
		<OperationSection title="Cluster reads" note="The chart's templates read these while the review was made.">
			<ul class="divide-y">
				{#each preview.lookups as lookup, index (index)}<EffectRow title={lookupTitle(lookup)} outcome={lookup.found ? { label: "Found", tone: "neutral" } : { label: "Not found", tone: "neutral" }} />{/each}
			</ul>
		</OperationSection>
	{/if}
{/if}
<OperationFooter {dialog}>
	{#if preview?.blockedReason}
		<p role="alert" class="wrap-anywhere rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">{preview.blockedReason}</p>
	{/if}
	{#if view.error}
		<p role="alert" class="wrap-anywhere rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">{view.error}</p>
	{/if}
	{#if confirmable}<p class="text-xs text-muted-foreground">Everything is checked again before the first write. If a step fails, earlier changes stay.</p>{/if}
	<div class="flex flex-wrap items-center justify-end gap-2">
		{#if onClose}<Button type="button" variant="ghost" disabled={busy} onclick={onClose}>Close</Button>{/if}
		<Button type="button" variant="outline" disabled={busy} onclick={onChange}>Change</Button>
		{#if confirmable && preview}
			<Button type="button" variant={preview.operation === "uninstall" ? "destructive" : "default"} disabled={busy} onclick={onConfirm}>{busy ? "Starting" : OPERATION_TEXT[preview.operation].confirm}</Button>
		{:else if view.phase === "unknown"}
			<Button type="button" onclick={onCheck}>Check again</Button>
		{:else if view.phase === "refused"}
			<Button type="button" onclick={onReviewAgain}>Review again</Button>
		{/if}
	</div>
</OperationFooter>
