<script lang="ts">
	import { type Snippet, untrack } from "svelte";
	import { createQuery } from "@tanstack/svelte-query";
	import { ArrowRight, RotateCcw } from "lucide-svelte";
	import TimestampText from "@/components/TimestampText.svelte";
	import { Badge, Button } from "@/components/ui/svelte";
	import { messageFromError } from "@/lib/error-redaction";
	import { finiteRead } from "@/lib/finite-read-lifecycle";
	import { rolloutPartial } from "@/lib/partial-evidence";
	import type { PathStateDetailTab } from "@/lib/path-state";
	import { queryKeys } from "@/lib/queryKeys";
	import { RESOURCE_RECOVERY_INTERVAL } from "@/lib/resource-watch";
	import type {
		RolloutDiagnosis,
		RolloutEvidence,
		RolloutObjectRef,
		RolloutRevision,
	} from "@/lib/rollout-types";
	import { getRolloutDiagnosis, type TauriClient } from "@/lib/tauri";
	import type { ResourceSummary } from "@/lib/types";
	import { readTicket, type ObservedRead } from "./history";
	import { useObservedHistory } from "./history-context";
	import ObservedChanges from "./ObservedChanges.svelte";
	import {
		affectedText,
		conditionText,
		evidenceText,
		failureTitle,
		imageText,
		isSameObject,
		isSettled,
		repeatsImagePull,
		missingRevisionText,
		namesNewImage,
		objectIdentity,
		objectLabel,
		REGISTRY_REASON_UNAVAILABLE,
		replicasText,
		resourceFromObject,
		revisionText,
		ROLLOUT_STATES,
	} from "./presentation";

	let {
		client,
		resource,
		kubeconfigSourceKey,
		onInspect,
		record = false,
		onObservedChange,
		onDiagnosis,
		quote,
	}: {
		client: TauriClient;
		resource: ResourceSummary;
		kubeconfigSourceKey?: string;
		onInspect?: (resource: ResourceSummary, tab?: PathStateDetailTab) => void;
		/** Whether this view keeps the history of the investigation. */
		record?: boolean;
		/** A read found a change. Only a recorded view reports it. */
		onObservedChange?: () => void;
		/** What the last read of `resource` found, so its owner can agree with it. */
		onDiagnosis?: (resource: ResourceSummary, diagnosis: RolloutDiagnosis | undefined) => void;
		/** Renders a reported message. The Details tab links to the section that already states it. */
		quote?: Snippet<[string]>;
	} = $props();

	const query = createQuery<ObservedRead>(() => ({
		...finiteRead({
			queryKey: queryKeys.rolloutDiagnosis(resource, kubeconfigSourceKey),
			label: "detail.rollout",
			read: async (cancellable) => {
				const ticket = readTicket();
				const diagnosis = await getRolloutDiagnosis(
					client,
					{
						cluster: resource.cluster,
						kind: resource.kind,
						name: resource.name,
						namespace: resource.namespace ?? "",
						uid: resource.uid,
					},
					kubeconfigSourceKey,
					cancellable,
				);
				return { ticket, diagnosis };
			},
		}),
		retry: false,
		staleTime: 0,
		// A Pod without a Deployment never gains one.
		refetchInterval: ({ state }) => state.data?.diagnosis.state === "notApplicable" ? false : RESOURCE_RECOVERY_INTERVAL,
	}));
	const diagnosis = $derived(query.data?.diagnosis);
	const partial = $derived(rolloutPartial(diagnosis?.gaps ?? []));
	$effect(() => onDiagnosis?.(resource, diagnosis));
	const history = untrack(() => record) ? useObservedHistory() : undefined;
	history?.open();
	$effect(() => {
		const { data, dataUpdatedAt } = query;
		if (data) untrack(() => {
			if (history?.observe(data, dataUpdatedAt)) onObservedChange?.();
		});
	});
	$effect(() => {
		const { error, errorUpdatedAt } = query;
		if (error) untrack(() => history?.failed(resource, messageFromError(error), errorUpdatedAt));
	});
	/** The details already show this object, so a link to it leads nowhere. */
	function isOpen(object: RolloutObjectRef): boolean {
		return record && isSameObject(resource, object);
	}
	const nextSteps = $derived((diagnosis?.next ?? []).filter((step) => step.tab !== "details" || !isOpen(step.object)));
	const observed = $derived(history?.view(resource) ?? null);
</script>

{#snippet objectLink(object: RolloutObjectRef)}
	{#if onInspect}
		<button
			type="button"
			class="block max-w-full truncate text-left text-xs font-medium underline underline-offset-2 hover:text-muted-foreground"
			title={objectIdentity(object)}
			aria-label={`Open ${objectLabel(object)}`}
			onclick={() => onInspect(resourceFromObject(object))}
		>{objectLabel(object)}</button>
	{:else}
		<span title={objectIdentity(object)}>{objectLabel(object)}</span>
	{/if}
{/snippet}

{#snippet message(text: string)}
	{#if quote}{@render quote(text)}{:else}<p class="break-words">{text}</p>{/if}
{/snippet}

{#snippet source(evidence: RolloutEvidence)}
	<p class="break-words text-[0.6875rem] text-muted-foreground" title={objectIdentity(evidence.object)}>
		{evidenceText(evidence)}
	</p>
{/snippet}

{#snippet revisionRow(label: string, revision: RolloutRevision | null, missing: string)}
	<dt class="text-muted-foreground">{label}</dt>
	<dd class="min-w-0">
		{#if revision}
			<div>{revisionText(revision)}</div>
			{#each revision.images as image (`${image.init}:${image.container}`)}
				<div class="break-all">{imageText(image)}</div>
			{/each}
			{@render objectLink(revision.object)}
			{#each revision.evidence as evidence (evidence.path)}{@render source(evidence)}{/each}
		{:else}
			{missing}
		{/if}
	</dd>
{/snippet}

{#if diagnosis && !isSettled(diagnosis)}
	{@const state = ROLLOUT_STATES[diagnosis.state]}
	<section class="mb-3 flex min-w-0 flex-col gap-3 rounded-md border bg-background/70 p-3" aria-label="Rollout diagnosis">
		<div class="flex flex-wrap items-center justify-between gap-2">
			<div class="flex flex-wrap items-center gap-2">
				<h4 class="text-xs font-semibold uppercase text-muted-foreground">Rollout diagnosis</h4>
				<Badge variant={state.tone === "error" ? "destructive" : "outline"}>{state.label}</Badge>
				{#if partial}<Badge variant="outline" class="border-dashed">{partial}</Badge>{/if}
			</div>
			<Button
				type="button"
				variant="ghost"
				size="icon-sm"
				aria-label="Refresh rollout diagnosis"
				onclick={() => void query.refetch()}
			><RotateCcw /></Button>
		</div>
		<p class="break-words text-sm">{diagnosis.summary}</p>
		{#if query.isRefetchError}
			<p class="text-xs text-muted-foreground">
				Refresh failed: {messageFromError(query.error)}. Showing the last result.
			</p>
		{/if}

		<dl class="grid grid-cols-[7rem_minmax(0,1fr)] gap-x-3 gap-y-2 text-xs">
			{#if diagnosis.deployment && !isOpen(diagnosis.deployment)}
				<dt class="text-muted-foreground">Deployment</dt>
				<dd class="min-w-0">{@render objectLink(diagnosis.deployment)}</dd>
			{/if}
			{#if diagnosis.replicas}
				<dt class="text-muted-foreground">Replicas</dt>
				<dd>
					<div>{replicasText(diagnosis)}</div>
					{@render source(diagnosis.replicas.evidence)}
				</dd>
				{@render revisionRow("New revision", diagnosis.newRevision, missingRevisionText(diagnosis, "new"))}
				{@render revisionRow("Last available", diagnosis.lastAvailable, missingRevisionText(diagnosis, "lastAvailable"))}
			{/if}
		</dl>

		{#each diagnosis.failures as failure, index (index)}
			<div class="flex min-w-0 flex-col gap-1.5 rounded-md border border-l-4 border-l-destructive bg-surface-1 px-3 py-2 text-xs">
				<div class="flex flex-wrap items-center gap-2">
					<span class="font-semibold">{failureTitle(failure)}</span>
					<Badge variant="destructive">{failure.reason}</Badge>
					<span class="text-muted-foreground">{affectedText(failure)}</span>
				</div>
				{#if failure.message && !repeatsImagePull(failure)}{@render message(failure.message)}{/if}
				{#if failure.image && !namesNewImage(diagnosis, failure)}<p class="break-all">{failure.image}</p>{/if}
				{#if failure.lastExit}<p>Last exit: {failure.lastExit}</p>{/if}
				{@render source(failure.evidence)}
				{#if failure.kind === "imagePull"}
					{#if failure.registryReason}
						<p class="break-words">Registry reason: {failure.registryReason.message}</p>
						{#if evidenceText(failure.registryReason.evidence) !== evidenceText(failure.evidence)}
							{@render source(failure.registryReason.evidence)}
						{/if}
					{:else}
						<p>{REGISTRY_REASON_UNAVAILABLE}</p>
					{/if}
				{/if}
				<div class="flex flex-wrap gap-x-3 gap-y-1">
					{#each failure.pods.filter((pod) => !isOpen(pod)) as pod (pod.uid)}{@render objectLink(pod)}{/each}
				</div>
			</div>
		{/each}

		{#each diagnosis.conditions as condition (condition.conditionType)}
			<div class="flex min-w-0 flex-col gap-1 rounded-md border bg-surface-1 px-3 py-2 text-xs">
				<div class="font-semibold">{conditionText(condition)}</div>
				{#if condition.message}<p class="break-words">{condition.message}</p>{/if}
				{@render source(condition.evidence)}
			</div>
		{/each}

		{#if diagnosis.gaps.length > 0}
			<div class="rounded-md border border-amber-500/30 bg-amber-500/5 px-3 py-2 text-xs">
				<div class="font-semibold">Missing evidence</div>
				{#each diagnosis.gaps as gap (gap.message)}<p class="break-words">{gap.message}</p>{/each}
			</div>
		{/if}

		{#if diagnosis.events.length > 0}
			<div class="flex min-w-0 flex-col gap-2 text-xs">
				<div class="font-semibold">Warning Events</div>
				{#each diagnosis.events as event, index (index)}
					<div class="min-w-0">
						<div class="flex flex-wrap gap-2">
							<span class="font-semibold">{event.reason}</span>
							<TimestampText value={event.lastSeenAt} class="text-muted-foreground" />
							{#if event.count > 1}<span class="text-muted-foreground">{event.count} times</span>{/if}
						</div>
						<!-- With several failures, "the failure above" would not say which one. -->
						{#if diagnosis.failures.length === 1 && diagnosis.failures[0].message === event.message && !repeatsImagePull(diagnosis.failures[0])}
							<p>Same message as the failure above.</p>
						{:else}{@render message(event.message)}{/if}
						{@render source(event.evidence)}
					</div>
				{/each}
			</div>
		{:else if !diagnosis.gaps.some((gap) => gap.kind === "Event")}
			<p class="text-xs text-muted-foreground">No warning Events are kept for these objects.</p>
		{/if}

		{#if onInspect && nextSteps.length > 0}
			<div class="flex flex-wrap gap-2" aria-label="Next objects to open" role="group">
				{#each nextSteps as step (step.label)}
					<Button
						type="button"
						variant="outline"
						size="sm"
						class="max-w-full"
						title={objectIdentity(step.object)}
						onclick={() => onInspect(resourceFromObject(step.object), step.tab)}
					>
						<span class="truncate">{step.label}</span>
						<ArrowRight data-icon="inline-end" />
					</Button>
				{/each}
			</div>
		{/if}
	</section>
{:else if query.isError && !diagnosis}
	<p class="text-xs text-muted-foreground" role="status">
		Rollout diagnosis unavailable: {messageFromError(query.error)}
	</p>
{/if}

{#if observed}
	<ObservedChanges
		view={observed}
		healthy={diagnosis?.state === "healthy" && !query.isRefetchError ? diagnosis.summary : null}
		unobservedPods={diagnosis?.unobservedPods ?? 0}
	/>
{/if}
