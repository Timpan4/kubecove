<script lang="ts">
	import { createQuery, useQueryClient } from "@tanstack/svelte-query";
	import { untrack } from "svelte";
	import { Badge, Button, Spinner } from "@/components/ui/svelte";
	import { STATUS_BADGE_STYLES } from "@/components/status-badge-styles";
	import type { DeliveryObjectRef } from "@/lib/delivery-types";
	import { messageFromError } from "@/lib/error-redaction";
	import type { FluxOperationKind } from "@/lib/flux-operations-types";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { queryKeys, queryMatchers } from "@/lib/queryKeys";
	import { getFluxOperationState, type TauriClient } from "@/lib/tauri";
	import { RESOURCE_RECOVERY_INTERVAL } from "@/lib/resource-watch";
	import type { ResourceSummary } from "@/lib/types";
	import type { WorkspaceReadContext } from "@/lib/workspaceReadContext";
	import RecoveryPanel from "../recovery/RecoveryPanel.svelte";
	import { getRecoveryTracker } from "../recovery/recovery-tracker";
	import FluxOperationReview from "./FluxOperationReview.svelte";
	import FluxOperationRow from "./FluxOperationRow.svelte";
	import { createFluxOperationSession, type FluxOperationScope, type FluxReview } from "./flux-operation-session";
	import { FOUND, fluxOperationTarget, isSourceKind, shownOperations } from "./flux-operations-model";
	import { canStillArrive, fluxSubmissionKey, followSubmission, getFluxSubmissions } from "./flux-submissions";

	let {
		client,
		resource,
		uid,
		workspace,
		active,
		formatTime,
		onOpenObject,
	}: {
		client: TauriClient;
		resource: ResourceSummary;
		/** The UID of the opened object. Undefined until it was read. */
		uid: string | undefined;
		workspace: WorkspaceReadContext;
		active: boolean;
		formatTime: (timestamp: string) => string;
		onOpenObject: (object: DeliveryObjectRef) => void;
	} = $props();

	const queryClient = useQueryClient();
	const submissions = getFluxSubmissions(queryClient);
	const tracker = getRecoveryTracker(queryClient);
	const target = $derived(fluxOperationTarget(resource, uid));
	const scope = $derived<FluxOperationScope | null>(target && workspace.sourceReady
		? { target, workspaceId: workspace.workspaceId, kubeconfigSourceKey: workspace.kubeconfigSourceKey }
		: null);
	const submission = $derived(scope ? $submissions.get(fluxSubmissionKey(scope)) : undefined);
	const operations = createQuery(() => {
		const current = scope;
		const sent = submission;
		return {
			queryKey: queryKeys.fluxOperationState(resource, workspace.kubeconfigSourceKey, uid),
			queryFn: async () => {
				if (!current) throw new Error("The Flux object is not known yet.");
				const startedAt = Date.now();
				return { startedAt, state: await getFluxOperationState(client, { target: current.target, kubeconfigEnvVar: current.kubeconfigSourceKey }) };
			},
			refetchInterval: ({ state }) => (sent && canStillArrive(sent, state.data?.startedAt) ? RESOURCE_RECOVERY_INTERVAL : false),
			enabled: active && current !== null,
			retry: false,
			staleTime: 0,
		};
	});
	const loading = loadingDelay(() => scope !== null && operations.isPending);

	function refresh({ target: written, kubeconfigSourceKey }: FluxOperationScope) {
		const { clusterContext: cluster, ...identity } = written;
		void queryClient.invalidateQueries({ predicate: queryMatchers.fluxOperation({ ...identity, cluster }, kubeconfigSourceKey) });
	}
	const session = untrack(() => createFluxOperationSession({
		client,
		onSubmitted: (submission) => {
			submissions.record(submission);
			followSubmission(tracker, submission);
			refresh(submission.scope);
		},
		onRefused: refresh,
	}));
	let review = $state.raw<FluxReview | null>(null);
	$effect.pre(() => session.retarget(scope));
	$effect(() => session.subscribe((next) => (review = next)));
	// A review that is left behind can no longer be submitted.
	$effect(() => () => session.close());

	const current = $derived(operations.data?.state);
	const shown = $derived(current && shownOperations(current));
	const source = $derived(isSourceKind(resource.kind));
	const reviewed = $derived(current?.operations.find(({ operation }) => operation === review?.operation));
	const recoveryKey = $derived(scope ? fluxSubmissionKey(scope) : "");
	/** Without a baseline nothing is followed, and an earlier request's result must not stand in. */
	const recovery = $derived(submission?.snapshot ? $tracker.get(recoveryKey) : undefined);
	const lost = $derived(submission?.result.submission === "unconfirmed");
	/** A report can find a request whose answer was lost. */
	const unconfirmed = $derived(lost && recovery?.unconfirmed !== null);
	/** The lost request can still arrive. */
	const waiting = $derived(recovery?.blocking === true || (submission !== undefined && canStillArrive(submission, operations.data?.startedAt)));
	// The state shown is from before the request that was just found, or that can no longer arrive.
	let waited = false;
	$effect(() => {
		if (waited && !waiting && scope) refresh(scope);
		waited = waiting;
	});
	// The tracker forgets its operations when the workspace is left, so a kept request is followed again.
	$effect(() => {
		if (submission && !recovery) untrack(() => followSubmission(tracker, submission));
	});
	const start = (operation: FluxOperationKind) => void session.review(operation);
	const badge = $derived(STATUS_BADGE_STYLES[current?.suspended ? "warning" : "neutral"]);
</script>

<section aria-label="Flux operations" class="flex min-w-0 flex-col gap-3 text-sm">
	<div class="flex flex-wrap items-center gap-2 border-b pb-3">
		<h3 class="text-xs font-semibold uppercase text-muted-foreground">Flux operations</h3>
		{#if current && !current.unsupportedReason}<Badge variant={badge.variant} class={badge.className}>{current.suspended ? "Suspended" : "Active"}</Badge>{/if}
		{#if loading.shown}<span class="flex items-center gap-2 text-xs text-muted-foreground"><Spinner />Reading what Flux allows</span>{/if}
	</div>

	{#if !workspace.sourceReady}
		<p class="text-xs text-muted-foreground">The selected Kubernetes context is unavailable.</p>
	{:else if !uid}
		<p class="text-xs text-muted-foreground">Operations are available once this object's details are loaded.</p>
	{/if}
	{#if operations.isError}
		<div role="alert" class="flex flex-wrap items-center justify-between gap-2 rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">
			<span class="min-w-0 wrap-anywhere">Flux operations could not be read. {messageFromError(operations.error)}</span>
			<Button type="button" variant="outline" size="sm" disabled={operations.isFetching} onclick={() => void operations.refetch()}>Retry</Button>
		</div>
	{/if}

	{#if submission}
		<div role="status" class={["rounded-md border p-3 text-xs", unconfirmed ? "border-amber-500/35 bg-amber-500/5" : "bg-background/70"]}>
			<p class="font-semibold">{unconfirmed ? "Request unconfirmed" : "Request accepted"}</p>
			<p class="mt-1 break-words">{lost && !unconfirmed ? FOUND : submission.result.message}</p>
			{#if waiting}<p class="mt-1">Waiting to see whether Kubernetes stored the request.</p>{/if}
			{#if submission.snapshotError}<p class="mt-1 wrap-anywhere">The state before this operation could not be read, so its result cannot be followed. {submission.snapshotError}</p>{/if}
		</div>
		{#if recovery}<RecoveryPanel {recovery} answerShown onCheck={() => void tracker.check(recoveryKey)} />{/if}
	{/if}

	{#if current?.unsupportedReason}
		<p class="text-xs text-muted-foreground">{current.unsupportedReason}</p>
	{:else if shown}
		<div class="divide-y">
			{#each shown as row (row.operation)}<FluxOperationRow {row} {source} disabled={operations.isError || waiting} onReview={start} />{/each}
		</div>
	{/if}
</section>

{#if review}
	<FluxOperationReview
		{review}
		permission={reviewed?.permission}
		available={reviewed?.available === true}
		{formatTime}
		onSubmit={() => void session.submit()}
		onClose={session.close}
		onReviewAgain={() => review && start(review.operation)}
		onOpenObject={(object) => {
			session.close();
			onOpenObject(object);
		}}
	/>
{/if}
