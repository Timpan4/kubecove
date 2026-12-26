<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import { RefreshCw, Wrench } from "lucide-svelte";
	import { untrack } from "svelte";
	import AreaPage from "@/components/AreaPage.svelte";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import { Button, Spinner } from "@/components/ui/svelte";
	import { createPlanSession, PlanDialog, PlanRunNotice } from "@/features/plans";
	import type { AreaPageProps } from "@/lib/area-props";
	import { finiteRead } from "@/lib/finite-read-lifecycle";
	import type { GitOpsAdminChange } from "@/lib/gitops-admin-types";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { queryKeys } from "@/lib/queryKeys";
	import { getArgoAdminInventory, getFluxAdminInventory, getGitOpsSharedFailures, previewGitOpsAdministration } from "@/lib/tauri-gitops-admin";
	import { gapLines } from "./admin-rows";
	import ArgoAdministration from "./ArgoAdministration.svelte";
	import { providerFailures } from "./failures";
	import FluxAdministration from "./FluxAdministration.svelte";
	import SharedFailures from "./SharedFailures.svelte";

	let { client, context, kubeconfigEnvVar, namespaces, ready, onBack, onOpenResource }: AreaPageProps & { onBack: () => void } = $props();

	const scope = $derived([...namespaces]);
	const options = $derived({ enabled: ready, retry: false, staleTime: 30_000 });
	const failures = createQuery(() => ({
		...finiteRead({
			queryKey: queryKeys.gitOpsSharedFailures(context, scope, kubeconfigEnvVar),
			label: "gitops.admin.failures",
			read: (request) => getGitOpsSharedFailures(client, context, scope, kubeconfigEnvVar, request),
		}),
		...options,
	}));
	const argo = createQuery(() => ({
		...finiteRead({
			queryKey: queryKeys.gitOpsArgoAdmin(context, scope, kubeconfigEnvVar),
			label: "gitops.admin.argo",
			read: (request) => getArgoAdminInventory(client, context, scope, kubeconfigEnvVar, request),
		}),
		...options,
	}));
	const flux = createQuery(() => ({
		...finiteRead({
			queryKey: queryKeys.gitOpsFluxAdmin(context, scope, kubeconfigEnvVar),
			label: "gitops.admin.flux",
			read: (request) => getFluxAdminInventory(client, context, scope, kubeconfigEnvVar, request),
		}),
		...options,
	}));
	const reading = $derived(failures.isFetching || argo.isFetching || flux.isFetching);
	const failuresLoading = loadingDelay(() => failures.isPending);
	const argoLoading = loadingDelay(() => argo.isPending);
	const fluxLoading = loadingDelay(() => flux.isPending);

	function refresh() {
		for (const read of [failures, argo, flux]) void read.refetch();
	}

	// Reviewed changes. The backend session owns a run, so leaving the page only ends this view of it.
	let runs = $state(0);
	const session = untrack(() => createPlanSession({ client, onStarted: () => (runs += 1), onFinished: refresh }));
	$effect(() => () => session.reset());
	let runsError = $state<string | null>(null);
	$effect(() => {
		if (!ready) return;
		const target = context;
		void untrack(() => session.reconnect((run) => run.kind === "gitOpsAdministration" && run.clusterContext === target)).then((error) => (runsError = error));
	});
	const review = (namespace: string, change: GitOpsAdminChange) =>
		void session.review(() => previewGitOpsAdministration(client, { clusterContext: context, namespace, change, kubeconfigEnvVar }));

	const shown = $derived(failures.data ? providerFailures(failures.data) : []);
	const gaps = $derived(gapLines(failures.data?.readGaps ?? []));
	const partial = $derived(failures.data !== undefined && (!failures.data.complete || gaps.length > 0));
</script>

{#snippet loadError(error: unknown, title: string, stale: boolean)}
	<FriendlyError mode="compact" {error} context={{ operation: "resourcesLoad", fallbackTitle: stale ? `${title} could not be read again` : `${title} could not be read`, partial: true }} />
{/snippet}
{#snippet loading(text: string)}
	<p class="flex items-center gap-2 text-xs text-muted-foreground"><Spinner />{text}</p>
{/snippet}

<AreaPage icon={Wrench} title="Administration" {context} backLabel="Back to GitOps" {onBack}>
	{#snippet actions()}
		<Button type="button" variant="outline" size="sm" disabled={!ready || reading} onclick={refresh}>
			<RefreshCw data-icon="inline-start" class={reading ? "animate-spin" : ""} />Refresh administration
		</Button>
	{/snippet}

	{#if !ready}
		<p class="text-xs text-muted-foreground">The selected Kubernetes context is unavailable.</p>
	{/if}
	<PlanRunNotice {session} />
	{#if runsError}<p role="alert" class="wrap-anywhere text-xs text-destructive">Earlier runs could not be read. {runsError}</p>{/if}

	{#if failures.isError}{@render loadError(failures.error, "Shared failures", failures.data !== undefined)}{/if}
	{#if failuresLoading.shown}
		{@render loading("Looking for shared failures")}
	{:else if failures.data && !failuresLoading.active}
		{#each shown as provider (provider.provider)}
			<SharedFailures failures={provider} {onOpenResource} />
		{:else}
			<p class="text-xs text-muted-foreground">{partial ? "No failure was found in what could be read." : "No object reports a failure."}</p>
		{/each}
		{#if partial}
			<div role="group" aria-label="Missing coverage" class="flex flex-col gap-1 rounded-md border border-amber-500/35 bg-amber-500/5 p-3 text-xs">
				<div class="font-semibold">Missing coverage</div>
				<p>Some affected objects may be missing.</p>
				{#each gaps as gap, index (index)}<p class="wrap-anywhere">{gap}</p>{/each}
			</div>
		{/if}
	{/if}

	{#if ready}
		<section aria-label="Argo CD administration" aria-busy={argo.isFetching} class="@container flex min-w-0 flex-col gap-3 rounded-lg border bg-surface-1 px-3 py-2.5 text-xs shadow-sm">
			<h3 class="font-heading text-sm font-semibold">Argo CD administration</h3>
			{#if argo.isError}{@render loadError(argo.error, "Argo CD administration", argo.data !== undefined)}{/if}
			{#if argoLoading.shown}
				{@render loading("Reading Argo CD administration")}
			{:else if argo.data && !argoLoading.active}
				<ArgoAdministration {client} {context} {kubeconfigEnvVar} inventory={argo.data} {runs} onReview={review} />
			{/if}
		</section>
		<section aria-label="Flux administration" aria-busy={flux.isFetching} class="@container flex min-w-0 flex-col gap-3 rounded-lg border bg-surface-1 px-3 py-2.5 text-xs shadow-sm">
			<h3 class="font-heading text-sm font-semibold">Flux administration</h3>
			{#if flux.isError}{@render loadError(flux.error, "Flux administration", flux.data !== undefined)}{/if}
			{#if fluxLoading.shown}
				{@render loading("Reading Flux administration")}
			{:else if flux.data && !fluxLoading.active}
				<FluxAdministration {client} {context} {kubeconfigEnvVar} inventory={flux.data} />
			{/if}
		</section>
	{/if}
</AreaPage>
<PlanDialog {session} subject="administration change" />
