<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import TimestampText from "@/components/TimestampText.svelte";
	import {
		Badge,
		Button,
		Empty,
		EmptyDescription,
		EmptyHeader,
		EmptyTitle,
		Spinner,
		Table,
		TableBody,
		TableCell,
		TableHead,
		TableHeader,
		TableRow,
	} from "@/components/ui/svelte";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { queryKeys } from "@/lib/queryKeys";
	import { createTauriClient, listNamespaces } from "@/lib/tauri";
	import type { NamespaceSummary } from "@/lib/types";
	import type { WorkspaceReadContext } from "@/lib/workspaceReadContext";

	import WorkspaceEventsView from "./workspace-events/WorkspaceEventsView.svelte";

	let eventScope = $state<{ namespace?: string }>();
	let {
		workspaceReadContext,
		onOpenNamespacePods,
		onInspect,
	}: {
		workspaceReadContext: WorkspaceReadContext;
		/** Filters the workspace's Pod table to one namespace. */
		onOpenNamespacePods: (namespace: string) => void;
		onInspect: (row: import("@/lib/types").ResourceSummary) => void;
	} = $props();

	const client = createTauriClient();
	const clusterContext = $derived(workspaceReadContext.clusterContext);
	const sourceReady = $derived(workspaceReadContext.sourceReady);
	const kubeconfigSourceKey = $derived(workspaceReadContext.kubeconfigSourceKey);
	const namespacesQuery = createQuery<NamespaceSummary[]>(() => ({
		queryKey: queryKeys.namespaces(clusterContext, kubeconfigSourceKey),
		queryFn: () => listNamespaces(client, clusterContext, kubeconfigSourceKey),
		enabled: Boolean(clusterContext) && sourceReady,
		retry: false,
	}));

	const namespaces = $derived(namespacesQuery.data ?? []);
	const namespaceError = $derived(
		workspaceReadContext.sourceError
			? workspaceReadContext.sourceError
			: namespacesQuery.isError
				? namespacesQuery.error
				: null,
	);
	const loading = loadingDelay(() => Boolean(clusterContext) && (!sourceReady || namespacesQuery.isPending));
</script>

{#if !clusterContext}
	<Empty class="min-h-40 border border-dashed">
		<EmptyHeader>
			<EmptyTitle>No cluster context</EmptyTitle>
			<EmptyDescription>Select a workspace with a cluster context.</EmptyDescription>
		</EmptyHeader>
	</Empty>
{:else if eventScope}
	<WorkspaceEventsView {onInspect} {workspaceReadContext} namespace={eventScope.namespace} onBack={() => eventScope = undefined} />
{:else}
	<div class="flex items-center justify-between gap-3">
		<div class="flex items-center gap-2 text-sm font-medium">
			Namespaces
			{#if namespacesQuery.isSuccess}<Badge variant="outline" class="tabular-nums">{namespaces.length}</Badge>{/if}
		</div>
		<Button variant="outline" size="sm" disabled={!sourceReady || Boolean(workspaceReadContext.sourceError)}
			onclick={() => eventScope = {}}>Cluster Events</Button>
	</div>
	{#if namespaceError}
		<FriendlyError
			error={namespaceError}
			context={{ operation: "resourcesLoad", fallbackTitle: "Failed to load namespaces" }}
		/>
	{:else if loading.active}
		{#if loading.shown}
			<div class="flex min-h-40 items-center justify-center gap-2 text-xs text-muted-foreground">
				<Spinner />
				<span>Loading namespaces</span>
			</div>
		{/if}
	{:else if namespaces.length === 0}
		<Empty class="min-h-40 border border-dashed">
			<EmptyHeader>
				<EmptyTitle>No namespaces found</EmptyTitle>
				<EmptyDescription>No namespaces returned for this context.</EmptyDescription>
			</EmptyHeader>
		</Empty>
	{:else}
		<Table aria-label="Namespaces">
			<TableHeader>
				<TableRow>
					<TableHead>Name</TableHead>
					<TableHead>Age</TableHead>
					<TableHead>Created</TableHead>
					<TableHead>Events</TableHead>
				</TableRow>
			</TableHeader>
			<TableBody>
				{#each namespaces as namespace (namespace.name)}
					<TableRow>
						<TableCell class="font-medium">
							<Button
								variant="link"
								size="sm"
								class="h-auto p-0 font-medium"
								title={`Show Pods in ${namespace.name}`}
								onclick={() => onOpenNamespacePods(namespace.name)}
							>
								{namespace.name}
							</Button>
						</TableCell>
						<TableCell>{namespace.age}</TableCell>
						<TableCell><TimestampText value={namespace.createdAt} relative={namespace.age} /></TableCell>
						<TableCell>
							<Button variant="outline" size="sm" aria-label={`Events in ${namespace.name}`}
								onclick={() => eventScope = { namespace: namespace.name }}>Events</Button>
						</TableCell>
					</TableRow>
				{/each}
			</TableBody>
		</Table>
	{/if}
{/if}
