<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import {
		Select,
		SelectContent,
		SelectGroup,
		SelectItem,
		SelectTrigger,
		SelectValue,
		TabsContent,
	} from "@/components/ui/svelte";
	import { isAppError, listDeploymentRevisions, listStatefulSetRevisions, type TauriClient } from "@/lib/tauri";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { queryKeys } from "@/lib/queryKeys";
	import type { DeploymentRevision, ResourceSummary, StatefulSetRevisions } from "@/lib/types";
	import {
		comparisonText,
		deploymentRevisionViewState,
		type WorkloadRevision,
		reconcileRevisionSelection,
		revisionLabel,
	} from "./deployment-revisions-model";
	import { buildCompactUnifiedDiff, buildRevisionImageDiff, diffLineClassName } from "./yamlTabDiff";

	let {
		client,
		resource,
		kubeconfigSourceKey,
		active,
	}: {
		client: TauriClient;
		resource: ResourceSummary;
		kubeconfigSourceKey?: string;
		active: boolean;
	} = $props();

	const stateful = $derived(resource.kind === "StatefulSet");
	const revisionsQuery = createQuery<DeploymentRevision[] | StatefulSetRevisions>(() => {
		const { cluster, name, namespace } = resource;
		const source = kubeconfigSourceKey;
		const read = stateful ? listStatefulSetRevisions : listDeploymentRevisions;
		return {
			queryKey: queryKeys.workloadRevisions(resource, source),
			queryFn: () => read(client, cluster, name, namespace ?? "", source),
			retry: false,
			staleTime: stateful ? 0 : 30_000,
			enabled: active,
		};
	});

	let selectedRevisionName = $state<string | null>(null);
	let comparisonRevisionName = $state<string | null>(null);
	const history = $derived(Array.isArray(revisionsQuery.data) ? undefined : revisionsQuery.data);
	const revisions = $derived<WorkloadRevision[]>(
		Array.isArray(revisionsQuery.data) ? revisionsQuery.data : history?.revisions ?? [],
	);
	const status = $derived(history
		? `Current · ${history.currentRevision ?? "Unknown"} | Update · ${history.updateRevision ?? "Unknown"}`
		: null);
	const viewState = $derived(
		deploymentRevisionViewState(
			revisionsQuery.isPending,
			revisionsQuery.isError && revisionsQuery.data === undefined,
			revisions,
		),
	);
	const loading = loadingDelay(() => viewState === "loading");
	const selectedRevision = $derived(
		revisions.find((revision) => revision.name === selectedRevisionName),
	);
	const comparisonRevision = $derived(
		revisions.find((revision) => revision.name === comparisonRevisionName),
	);
	const comparisonOptions = $derived(
		revisions.filter((revision) => revision.name !== selectedRevisionName),
	);
	const selectedText = $derived(selectedRevision ? comparisonText(selectedRevision) : null);
	const comparison = $derived(comparisonRevision ? comparisonText(comparisonRevision) : null);
	const diffLines = $derived(
		selectedText !== null && comparison !== null
			? (stateful ? buildRevisionImageDiff : buildCompactUnifiedDiff)(comparison, selectedText)
			: [],
	);

	$effect(() => {
		const selection = reconcileRevisionSelection(
			revisions,
			selectedRevisionName,
			comparisonRevisionName,
			history,
		);
		selectedRevisionName = selection.selectedName;
		comparisonRevisionName = selection.comparisonName;
	});
</script>

<TabsContent value="revisions" class="@container min-h-0 overflow-auto">
	{#if loading.active}
		{#if loading.shown}<p class="p-4 text-sm text-muted-foreground">Loading {resource.kind} revisions…</p>{/if}
	{:else if viewState === "error"}
		<p class="p-4 text-sm text-destructive">
			{#if stateful && isAppError(revisionsQuery.error) && revisionsQuery.error.kind === "forbidden"}
				Permission denied to get StatefulSets.
			{:else}
				Unable to load {resource.kind} revisions.
			{/if}
		</p>
	{:else}
		{#if revisionsQuery.isError}
			<p class="px-3 py-2 text-sm text-destructive">Unable to refresh {resource.kind} revisions. Showing the last loaded history.</p>
		{/if}
		{#if status}<p class="text-balance px-3 py-2 text-sm [overflow-wrap:anywhere]">{status}</p>{/if}
		{#if history?.truncated}
			<p class="px-3 py-2 text-sm text-muted-foreground">Partial history. More ControllerRevisions may exist.</p>
		{/if}
		{#if history?.forbidden}
			<p class="p-4 text-sm text-destructive">Permission denied to list ControllerRevisions.</p>
		{:else if viewState === "empty"}
			<p class="p-4 text-sm text-muted-foreground">{stateful ? "No owned ControllerRevisions were found." : "No controller-owned ReplicaSet revisions were found."}</p>
		{:else}
		<div class="grid min-h-0 grid-cols-1 gap-3 p-1 @min-[38rem]:grid-cols-[15rem_minmax(0,1fr)]">
			<div class="max-h-52 min-w-0 space-y-2 overflow-y-auto @min-[38rem]:max-h-none">
				{#each revisions as revision (revision.name)}
					<button
						type="button"
						aria-pressed={selectedRevision?.name === revision.name}
						class="w-full rounded-md border p-3 text-left text-sm hover:bg-muted/50 {selectedRevision?.name === revision.name ? 'border-primary bg-primary/5' : 'border-border'}"
						onclick={() => (selectedRevisionName = revision.name)}
					>
						<div class="font-medium">{revisionLabel(revision)}</div>
						<div class="mt-1 truncate text-xs text-muted-foreground">
							{"images" in revision ? revision.name : revision.changeCause ?? revision.name}
						</div>
						{#if stateful && revision.createdAt}
							<div class="mt-1 text-xs text-muted-foreground">{revision.createdAt}</div>
						{/if}
					</button>
				{/each}
			</div>
			<div class="min-w-0 rounded-md border">
				{#if stateful && viewState === "single"}
					<p class="p-3 text-sm">Container images</p>
					<pre class="whitespace-pre-wrap break-all p-3 text-xs">{selectedText ?? "Image summary unavailable."}</pre>
				{:else if viewState === "single"}
					<p class="p-4 text-sm text-muted-foreground">
						Only one revision is available; there is no other pod template to compare.
					</p>
				{:else if selectedRevision && comparisonRevision}
					<div class="flex flex-wrap items-center gap-2 border-b px-3 py-2 text-sm">
						<span class="font-medium">{revisionLabel(selectedRevision)}</span>
						<span class="text-muted-foreground">compared with</span>
						<Select
							value={comparisonRevisionName ?? undefined}
							items={comparisonOptions.map((revision) => ({
								value: revision.name,
								label: revisionLabel(revision),
							}))}
							onValueChange={(value: string) => (comparisonRevisionName = value)}
						>
							<SelectTrigger class="h-8 w-44" aria-label="Comparison revision">
								<SelectValue placeholder="Select revision" />
							</SelectTrigger>
							<SelectContent>
								<SelectGroup>
									{#each comparisonOptions as revision (revision.name)}
										<SelectItem value={revision.name}>{revisionLabel(revision)}</SelectItem>
									{/each}
								</SelectGroup>
							</SelectContent>
						</Select>
					</div>
					{#if stateful}<p class="px-3 pt-2 text-xs text-muted-foreground">Container images</p>{/if}
					{#if stateful && (selectedText === null || comparison === null)}
						<p class="p-3 text-sm">Image summary unavailable for one or both revisions.</p>
					{:else if stateful && selectedText === comparison}
						<p class="p-3 text-sm">No image changes.</p>
					{:else}
						<pre class="overflow-auto p-3 text-xs leading-5" class:whitespace-pre-wrap={stateful} class:break-all={stateful}>{#each diffLines as line}<span class={diffLineClassName(line.type)}>{line.text}{"\n"}</span>{/each}</pre>
					{/if}
				{/if}
			</div>
		</div>
		{/if}
	{/if}
</TabsContent>
