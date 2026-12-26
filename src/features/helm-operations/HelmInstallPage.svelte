<script lang="ts">
	import { Package } from "lucide-svelte";
	import { useQueryClient } from "@tanstack/svelte-query";
	import { untrack } from "svelte";
	import AreaPage from "@/components/AreaPage.svelte";
	import type { AreaPageProps } from "@/lib/area-props";
	import { queryKeys } from "@/lib/queryKeys";
	import HelmOperationFlow from "./HelmOperationFlow.svelte";
	import { createHelmOperationSession, type HelmOperationView } from "./helm-operation-session";
	import { isActiveRun, OPERATION_TEXT, reviewTitle, runTitle } from "./helm-operations-model";

	let { client, context, kubeconfigEnvVar, namespaces, ready, onBack, onOpenRelease }: AreaPageProps & { onBack: () => void; onOpenRelease: (name: string, namespace: string) => void } = $props();

	let view = $state.raw<HelmOperationView | null>(null);
	/** Another install starts with an empty form. */
	let round = $state(0);
	const queryClient = useQueryClient();
	// "Open release" looks for the new release in this list.
	const refresh = () => void queryClient.invalidateQueries({ queryKey: queryKeys.helmReleases(context, kubeconfigEnvVar) });
	const session = untrack(() => createHelmOperationSession({ client, onFinished: refresh }));
	$effect(() => session.subscribe((next) => (view = next)));
	$effect(() => {
		if (!ready) return;
		// Only an install that still runs comes back. A finished one is a release of its own.
		untrack(() => void session.reconnect((run) => run.operation === "install" && run.target.clusterContext === context && isActiveRun(run)));
	});
	// The backend keeps a run that this page leaves.
	$effect(() => () => session.reset());

	const run = $derived(view?.run ?? null);
	const task = $derived.by(() => {
		if (run) return { title: runTitle(run, view?.phase === "lost"), description: isActiveRun(run) && view?.phase !== "lost" ? "The run goes on when you leave this page." : "What Kubernetes answered for each step." };
		return view?.preview ? { title: reviewTitle(view.preview), description: view.preview.effect } : null;
	});
	/** Without a written record there is no release to open. */
	const installed = $derived(run && !isActiveRun(run) && view?.phase === "finished" && run.record.state === "applied" ? run.target : null);
</script>

<AreaPage icon={Package} title="Install chart" context={context} backLabel="Back to Helm" {onBack}>
	<div class="flex w-full max-w-3xl flex-col gap-4">
		{#if task}
			<div class="flex flex-col gap-1">
				<h3 class="wrap-anywhere text-sm font-semibold">{task.title}</h3>
				<p class="wrap-anywhere text-sm text-muted-foreground">{task.description}</p>
			</div>
		{:else}
			<p class="text-sm text-muted-foreground">{OPERATION_TEXT.install.description} It is installed in context {context}.</p>
		{/if}
		{#key round}
			<HelmOperationFlow {client} {context} {kubeconfigEnvVar} operation="install" {namespaces} {ready} dialog={false} {session} {view} closeLabel="Install another chart"
				onClose={() => { session.reset(); round += 1; }} onOpenRelease={installed ? () => onOpenRelease(installed.name, installed.namespace) : undefined} />
		{/key}
	</div>
</AreaPage>
