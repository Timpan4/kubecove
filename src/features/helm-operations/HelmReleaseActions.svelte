<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import { LockKeyhole } from "lucide-svelte";
	import { untrack } from "svelte";
	import AreaSection from "@/components/AreaSection.svelte";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import { STATUS_BADGE_STYLES } from "@/components/status-badge-styles";
	import { Badge, Button, Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, Spinner } from "@/components/ui/svelte";
	import type { AreaConnection } from "@/lib/area-props";
	import type { HelmOperationKind, HelmOperationState, HelmStorageKind } from "@/lib/helm-operations-types";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { queryKeys } from "@/lib/queryKeys";
	import { getHelmOperationState } from "@/lib/tauri-helm-operations";
	import type { HelmReleaseSummary } from "@/lib/types";
	import HelmOperationFlow from "./HelmOperationFlow.svelte";
	import { createHelmOperationSession, type HelmOperationView } from "./helm-operation-session";
	import { CONDITION_LABELS, formTitle, isActiveRun, objectTitle, OPERATION_TEXT, releaseName, reviewTitle, runStatus, runTitle } from "./helm-operations-model";

	let { client, context, kubeconfigEnvVar, release, ready, onReleaseChange }: AreaConnection & {
		/** The open release. Bind a review to its storage object and revision, not to its name alone. */
		release: HelmReleaseSummary;
		ready: boolean;
		/** Reads the release list, details and reconciliation again. */
		onReleaseChange: () => void;
	} = $props();

	const storageKind = $derived<HelmStorageKind>(release.storageKind === "ConfigMap" ? "ConfigMap" : "Secret");
	const target = $derived({ clusterContext: context, namespace: release.namespace, name: release.name });
	const query = createQuery(() => ({
		queryKey: queryKeys.helmOperationState(context, release.namespace, storageKind, release.storageName, kubeconfigEnvVar),
		queryFn: () => getHelmOperationState(client, { target, storageKind, kubeconfigEnvVar }),
		enabled: ready,
		retry: false,
		staleTime: 0,
	}));
	const loading = loadingDelay(() => ready && query.isPending);
	const current = $derived(query.data);

	/** The dialog keeps the release as it was when it opened, so a later read cannot change what is reviewed. */
	let opened = $state.raw<{ operation: HelmOperationKind; release?: HelmOperationState } | null>(null);
	let view = $state.raw<HelmOperationView | null>(null);
	let changed = false;

	function finished() {
		changed = true;
		// The refreshed list can replace this section, so an open result stays until it is closed.
		if (!opened) refresh();
	}
	function refresh() {
		if (!changed) return;
		changed = false;
		void query.refetch();
		onReleaseChange();
	}
	const session = untrack(() => createHelmOperationSession({ client, onFinished: finished }));
	$effect(() => session.subscribe((next) => (view = next)));
	$effect(() => {
		if (!ready) return;
		untrack(() => void session.reconnect((run) => run.target.clusterContext === context && releaseName(run.target) === releaseName(release)));
	});
	// The backend keeps a run that this view leaves.
	$effect(() => () => session.reset());

	const running = $derived(view?.run !== undefined && view?.run !== null && view.phase !== "lost" && isActiveRun(view.run));
	const starting = $derived(view?.phase === "starting");
	/** The details on this page belong to another revision than the one an operation would change. */
	const moved = $derived(current?.currentRevision !== undefined && release.revision !== undefined && current.currentRevision !== release.revision);
	const title = $derived.by(() => {
		if (view?.run) return runTitle(view.run, view.phase === "lost");
		if (view?.preview) return reviewTitle(view.preview);
		return opened ? formTitle(opened.operation, release) : "";
	});
	const description = $derived.by(() => {
		if (view?.run) return running ? "The run goes on when you hide it or leave this page." : "What Kubernetes answered for each step.";
		return view?.preview?.effect ?? (opened ? OPERATION_TEXT[opened.operation].description : "");
	});
	const status = $derived(view?.run ? runStatus(view.run, view.phase === "lost") : null);

	function open(operation: HelmOperationKind) {
		session.reset();
		opened = { operation, release: current };
	}
	function close() {
		if (starting) return;
		if (view?.phase === "refused" || view?.phase === "unknown") changed = true;
		if (!view?.run) session.reset();
		opened = null;
		refresh();
	}
</script>

<AreaSection title="Release operations">
	{#if !ready}
		<p class="text-muted-foreground">The selected Kubernetes context is unavailable.</p>
	{:else if loading.shown}
		<p class="flex items-center gap-2 text-muted-foreground"><Spinner class="size-3.5" />Reading what Helm allows</p>
	{/if}
	{#if query.isError}
		<FriendlyError error={query.error} mode="compact" />
		<div><Button type="button" variant="outline" size="sm" disabled={query.isFetching} onclick={() => void query.refetch()}>Retry</Button></div>
	{/if}
	{#if view?.run && !opened && status}
		{@const badge = STATUS_BADGE_STYLES[status.tone]}
		<div role="status" aria-label="Helm run" class="flex min-w-0 flex-wrap items-center gap-2 rounded-md border bg-background/70 px-3 py-2">
			<span class="font-medium">{OPERATION_TEXT[view.run.operation].label}</span>
			<Badge variant={badge.variant} class={badge.className}>{status.label}</Badge>
			<span class="min-w-0 flex-1 basis-40 wrap-anywhere text-muted-foreground">{status.message}</span>
			<Button type="button" variant="outline" size="sm" onclick={() => view?.run && (opened = { operation: view.run.operation, release: current })}>Show run</Button>
		</div>
	{/if}
	{#if current}
		<p class="text-sm font-medium">{CONDITION_LABELS[current.status]}{current.currentRevision === undefined ? "" : `, revision ${current.currentRevision}`}</p>
		{#if current.statusMessage}<p class="wrap-anywhere">{current.statusMessage}</p>{/if}
		{#each current.owners as owner (objectTitle(owner.object))}
			<div role="note" aria-label={`Managed by ${objectTitle(owner.object)}`} class="flex flex-col gap-1 rounded-md border border-amber-500/35 bg-amber-500/5 p-3">
				<p class="wrap-anywhere font-semibold">Managed by {objectTitle(owner.object)}</p>
				<p class="wrap-anywhere">{owner.message}</p>
				<p class="text-muted-foreground">Make a lasting change here:</p>
				<p class="wrap-anywhere">{owner.durableSource}</p>
			</div>
		{/each}
		{#if current.ownersGap}<p class="wrap-anywhere rounded-md border border-amber-500/35 bg-amber-500/5 p-3">It is not known whether Argo CD or Flux manages this release. {current.ownersGap}</p>{/if}
		{#if moved}
			<div class="flex flex-wrap items-center justify-between gap-2 rounded-md border border-amber-500/35 bg-amber-500/5 p-3">
				<p class="min-w-0 flex-1 basis-60">This page shows revision {release.revision}. Read the release again before you change it.</p>
				<Button type="button" variant="outline" size="sm" onclick={onReleaseChange}>Read again</Button>
			</div>
		{/if}
		<div class="divide-y">
			{#each current.operations as row (row.operation)}
				{@const text = OPERATION_TEXT[row.operation]}
				<div role="group" aria-label={text.label} class="flex items-start justify-between gap-3 py-3">
					{#if row.blockedReason}
						<p class="flex min-w-0 flex-1 items-start gap-1 text-muted-foreground"><LockKeyhole class="mt-0.5 size-3.5 shrink-0" aria-hidden="true" /><span class="min-w-0 wrap-anywhere">{row.blockedReason}</span></p>
					{:else}<p class="min-w-0 flex-1 text-muted-foreground">{text.description}</p>{/if}
					<Button type="button" variant="outline" size="sm" class="shrink-0" disabled={!row.available || !ready || query.isError || running || moved} onclick={() => open(row.operation)}>{text.label}</Button>
				</div>
			{/each}
		</div>
	{/if}
</AreaSection>

{#if opened}
	<Dialog open onOpenChange={(next: boolean) => { if (!next) close(); }}>
		<!-- A click beside the dialog would drop the input. A dismissal while the start is sent would hide its answer. -->
		<DialogContent class="max-h-[min(85vh,52rem)] max-w-3xl overflow-y-auto" escapeKeydownBehavior={starting ? "ignore" : "close"} interactOutsideBehavior={view?.run ? "close" : "ignore"}>
			<DialogHeader>
				<DialogTitle class="wrap-anywhere">{title}</DialogTitle>
				<DialogDescription class="wrap-anywhere">{description}</DialogDescription>
			</DialogHeader>
			<HelmOperationFlow {client} {context} {kubeconfigEnvVar} operation={opened.operation} release={opened.release} {ready} dialog {session} {view} closeLabel="Close" onClose={close} />
		</DialogContent>
	</Dialog>
{/if}
