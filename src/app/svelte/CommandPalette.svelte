<script lang="ts">
	import { createQuery, skipToken, useQueryClient } from "@tanstack/svelte-query";
	import { onMount, type Snippet } from "svelte";
	import { Box, Folder, PanelsTopLeft } from "lucide-svelte";
	import {
		CommandDialog,
		CommandEmpty,
		CommandGroup,
		CommandInput,
		CommandItem,
		CommandList,
	} from "@/components/ui/svelte";
	import {
		buildArgoSearchResources,
		buildPaletteResourceSearchIndex,
		buildGlobalSearchFetchKeys,
		buildNavigationEntries,
		buildNamespaceSearchIndex,
		RESOURCE_RESULT_CAP,
		filterNamespaces,
		filterNavigationEntries,
		type PaletteNavigationEntry,
	} from "@/features/command-palette/entries";
	import {
		contextCommands,
		detailCommands,
		type PaletteCommand,
		type PaletteDetailTarget,
	} from "@/features/command-palette/actions";
	import { resourceKey } from "@/lib/resource-identity";
	import { shouldToggleCommandPaletteShortcut } from "@/features/command-palette/shortcut";
	import {
		filterResourceSearchIndex,
		resourceScopeQuery,
	} from "@/features/resources";
	import {
		createTauriClient,
		detectArgoCD,
		detectFlux,
		listArgoApplicationSets,
		listArgoApplications,
		listArgoAppProjects,
		listKubeContexts,
		listNamespaces,
	} from "@/lib/tauri";
	import { queryKeys, queryMatchers } from "@/lib/queryKeys";
	import {
		makeNamespaceNode,
		type TreeNodeId,
	} from "@/lib/tree-nav";
	import type {
		ArgoApplicationSetSummary,
		ArgoApplicationSummary,
		ArgoAppProjectSummary,
		DiscoveredResourceKind,
		ResourceSummary,
		ResourceScopeResult,
		VersionedList,
	} from "@/lib/types";
	import type { SavedWorkspace } from "@/lib/workspace-model";
	import type { WorkspaceReadContext } from "@/lib/workspaceReadContext";
	import { settingsStore } from "@/lib/settings-store";
	import { treeNodeForResource } from "./workspaceNavigation";


	let {
	open = $bindable(false),
	workspace,
	workspaceReadContext,
	presentCustomResourceKinds,
	detailTarget,
	inSettings,
	onClusterChange,
	onNodeSelect,
	onResourceSelect,
	onOpenLauncher,
	onToggleSettings,
}: {
	open: boolean;
	workspace: SavedWorkspace;
	workspaceReadContext: WorkspaceReadContext;
	presentCustomResourceKinds: DiscoveredResourceKind[];
	detailTarget: PaletteDetailTarget | null;
	inSettings: boolean;
	onClusterChange: (context: string) => void;
	onNodeSelect: (id: TreeNodeId) => void;
	onResourceSelect: (resource: ResourceSummary, id: TreeNodeId) => void;
	onOpenLauncher: () => void;
	onToggleSettings: () => void;
} = $props();

	const client = createTauriClient();
	const queryClient = useQueryClient();
	let query = $state("");
	const showUnavailableGitOpsProviders = $derived(
		$settingsStore.showUnavailableGitOpsProviders,
	);

	const sourceReady = $derived(workspaceReadContext.sourceReady);
	const kubeconfigSourceKey = $derived(workspaceReadContext.kubeconfigSourceKey);
	// Observe the header's context list, including its selected kubeconfig source.
	const contextSource = $derived($settingsStore.kubeconfigSourceKey);
	const contextsQuery = createQuery(() => ({
		queryKey: queryKeys.kubeContexts(contextSource),
		queryFn: () => listKubeContexts(client, contextSource),
		enabled: false,
	}));
	const namespacesQuery = createQuery(() => ({
		queryKey: queryKeys.namespaces(workspace.scope.clusterContext, kubeconfigSourceKey),
		queryFn: () => listNamespaces(client, workspace.scope.clusterContext, kubeconfigSourceKey),
		select: (namespaces) => namespaces.map((namespace) => namespace.name),
		enabled: open && sourceReady,
		staleTime: 30_000,
		retry: false,
	}));

	const argoDetectionQuery = createQuery<boolean>(() => ({
		queryKey: queryKeys.argoDetect(workspace.scope.clusterContext, kubeconfigSourceKey),
		queryFn: () => detectArgoCD(client, workspace.scope.clusterContext, kubeconfigSourceKey),
		enabled: open && sourceReady && !namespacesQuery.isPending,
		staleTime: 60_000,
	}));
	const argoAppsQuery = createQuery<VersionedList<ArgoApplicationSummary>>(() => ({
		queryKey: queryKeys.argoApps(workspace.scope.clusterContext, kubeconfigSourceKey),
		queryFn: () =>
			listArgoApplications(client, workspace.scope.clusterContext, kubeconfigSourceKey),
		enabled: open && sourceReady && argoDetectionQuery.data === true,
		staleTime: 15_000,
	}));
	const argoAppSetsQuery = createQuery<VersionedList<ArgoApplicationSetSummary>>(() => ({
		queryKey: queryKeys.argoAppSets(workspace.scope.clusterContext, kubeconfigSourceKey),
		queryFn: () =>
			listArgoApplicationSets(client, workspace.scope.clusterContext, kubeconfigSourceKey),
		enabled: open && sourceReady && argoDetectionQuery.data === true,
		staleTime: 15_000,
	}));
	const argoProjectsQuery = createQuery<VersionedList<ArgoAppProjectSummary>>(() => ({
		queryKey: queryKeys.argoAppProjects(workspace.scope.clusterContext, kubeconfigSourceKey),
		queryFn: () =>
			listArgoAppProjects(client, workspace.scope.clusterContext, kubeconfigSourceKey),
		enabled: open && sourceReady && argoDetectionQuery.data === true,
		staleTime: 15_000,
	}));

	const fluxDetectionQuery = createQuery(() => ({
		queryKey: queryKeys.fluxDetect(workspace.scope.clusterContext, kubeconfigSourceKey),
		queryFn: () => detectFlux(client, workspace.scope.clusterContext, kubeconfigSourceKey),
		enabled: open && sourceReady && !namespacesQuery.isPending,
		staleTime: 60_000,
	}));
	const gitOpsDetectionReady = $derived(
		!argoDetectionQuery.isPending && !fluxDetectionQuery.isPending,
	);
	const fetchKeys = $derived(
		buildGlobalSearchFetchKeys(
			workspace.scope.namespaces,
			presentCustomResourceKinds,
			fluxDetectionQuery.data?.kinds ?? [],
		),
	);
	const resourcesQuery = createQuery<ResourceScopeResult>(() =>
		open
			? {
					...resourceScopeQuery(client, {
						clusterContext: workspace.scope.clusterContext,
						fetchKeys,
						kubeconfigSourceKey,
					}),
					enabled: sourceReady && gitOpsDetectionReady && fetchKeys.length > 0,
					gcTime: 0,
				}
			: { queryKey: queryKeys.idle("palette-resources"), queryFn: skipToken },
	);
	const argoSearchResources = $derived(
		buildArgoSearchResources(
			argoAppsQuery.data?.items ?? [],
			argoAppSetsQuery.data?.items ?? [],
			argoProjectsQuery.data?.items ?? [],
		),
	);

	const gitOpsNavigationVisible = $derived(
		argoDetectionQuery.data === true ||
			fluxDetectionQuery.data?.detected === true ||
			showUnavailableGitOpsProviders,
	);
	const navigationEntries = $derived(buildNavigationEntries(gitOpsNavigationVisible, inSettings));
	const commands = $derived.by(() => {
		if (!open) return [];
		const actions = detailCommands(detailTarget, workspaceReadContext);
		if (workspaceReadContext.clusterContexts.length > 1) {
			actions.push({
				id: "action:compare-contexts",
				label: "Compare contexts",
				run: () => onNodeSelect({ type: "section", section: "workspaceOverview" }),
			});
		}
		return actions;
	});
	const visibleCommands = $derived.by(() => {
		const term = query.trim().toLowerCase();
		const visible = commands.filter(({ label }) => label.toLowerCase().includes(term));
		if (open && sourceReady && contextsQuery.isSuccess) {
			visible.push(...contextCommands(contextsQuery.data, workspace.scope.clusterContext, query, onClusterChange));
		}
		return visible;
	});
	const hasQuery = $derived(query.trim().length > 0);
	const matches = $derived(filterNavigationEntries(navigationEntries, query));
	const headerActions = $derived(matches.filter((entry) => entry.action));
	const visibleNavigation = $derived(matches.filter((entry) => !entry.action));
	const namespaceIndex = $derived(buildNamespaceSearchIndex(namespacesQuery.data ?? []));
	const visibleNamespaces = $derived(
		hasQuery
			? filterNamespaces(namespaceIndex, query)
			: [],
	);
	const resourceSearchIndex = $derived.by(() => {
		if (!open) return [];
		const warmedRows = resourcesQuery.data?.resources ?? [];
		const cached: [readonly unknown[], Pick<ResourceScopeResult, "resources"> | undefined][] =
			queryClient
				.getQueriesData<Pick<ResourceScopeResult, "resources">>({
					predicate: queryMatchers.resourceLists(workspace.scope.clusterContext, kubeconfigSourceKey),
				})
				.map(([key, data]) => [
					key,
					data
						? {
								resources: data.resources.filter(
									(row) => row.cluster === workspace.scope.clusterContext,
								),
							}
						: undefined,
				]);
		return buildPaletteResourceSearchIndex(
			warmedRows,
			argoSearchResources,
			cached,
		);
	});
	const visibleResources = $derived(
		hasQuery
			? filterResourceSearchIndex(resourceSearchIndex, query, "", RESOURCE_RESULT_CAP)
			: [],
	);
	const hasResults = $derived(
		visibleCommands.length > 0 || matches.length > 0 || visibleNamespaces.length > 0 || visibleResources.length > 0,
	);

	onMount(() => {
		const handler = (event: KeyboardEvent) => {
			if (!shouldToggleCommandPaletteShortcut(event)) return;
			if (!open && event.target instanceof Element && event.target.closest('[role="dialog"], [role="alertdialog"]')) return;
			event.preventDefault();
			event.stopPropagation();
			if (open) close();
			else open = true;
		};
		window.addEventListener("keydown", handler, { capture: true });
		return () => {
			window.removeEventListener("keydown", handler, { capture: true });
		};
	});

	function close() {
		open = false;
		query = "";
	}

	function selectNavigation(entry: PaletteNavigationEntry) {
		close();
		if (entry.action === "settings") onToggleSettings();
		else if (entry.action === "launcher") onOpenLauncher();
		else if (entry.nodeId) onNodeSelect(entry.nodeId);
	}

	function selectCommand(command: PaletteCommand) {
		if (!open || !visibleCommands.includes(command)) return;
		close();
		command.run();
	}

	function selectNamespace(namespace: string) {
		close();
		onNodeSelect(makeNamespaceNode(namespace).id);
	}

	function selectResource(resource: ResourceSummary) {
		close();
		onResourceSelect(resource, treeNodeForResource(resource));
	}

</script>

{#snippet group(label: string, items: Snippet)}
	<CommandGroup value={label}>
		<div role="group" aria-label={label}>
			<div class="px-2 py-1 text-xs font-medium text-muted-foreground">{label}</div>
			{@render items()}
		</div>
	</CommandGroup>
{/snippet}

{#snippet navigationItem(entry: PaletteNavigationEntry)}
	<CommandItem value={entry.id} onSelect={() => selectNavigation(entry)}>
		<PanelsTopLeft class="shrink-0 text-muted-foreground" />
		<span class="truncate">{entry.label}</span>
	</CommandItem>
{/snippet}

<CommandDialog
	{open}
	onOpenChange={(next: boolean) => {
		open = next;
		if (!next) query = "";
	}}
	title="Search"
	description="Search views, namespaces, resources, and actions"
	shouldFilter={false}
>
	<CommandInput
		value={query}
		oninput={(event: Event) => {
			query = event.currentTarget instanceof HTMLInputElement ? event.currentTarget.value : "";
		}}
		placeholder="Search views, namespaces, resources, and actions..."
	/>
	<CommandList>
		{#if !hasResults}
			<CommandEmpty>No results found.</CommandEmpty>
		{/if}
		{#if visibleResources.length > 0}
			{#snippet resources()}
				{#each visibleResources as resource}
					<CommandItem value={`resource:${resourceKey(resource)}`} onSelect={() => selectResource(resource)}>
						<Box class="shrink-0 text-muted-foreground" />
						<span class="truncate">{resource.name}</span>
						<span class="ml-auto flex shrink-0 items-center gap-2 text-xs text-muted-foreground">
							<span>{resource.cluster}</span>
							{#if resource.namespace}<span>{resource.namespace}</span>{/if}
							<span>{resource.kind}</span>
						</span>
					</CommandItem>
				{/each}
			{/snippet}
			{@render group("Resources", resources)}
		{/if}
		{#if visibleNamespaces.length > 0}
			{#snippet namespaces()}
				{#each visibleNamespaces as namespace}
					<CommandItem value={`namespace:${namespace}`} onSelect={() => selectNamespace(namespace)}>
						<Folder class="shrink-0 text-muted-foreground" />
						<span class="truncate">{namespace}</span>
					</CommandItem>
				{/each}
			{/snippet}
			{@render group("Namespaces", namespaces)}
		{/if}
		{#if headerActions.length > 0 || visibleCommands.length > 0}
			{#snippet actions()}
				{#each headerActions as entry}
					{@render navigationItem(entry)}
				{/each}
				{#each visibleCommands as command (command.id)}
					<CommandItem value={command.id} onSelect={() => selectCommand(command)}>
						<PanelsTopLeft class="shrink-0 text-muted-foreground" />
						<span class="truncate" title={command.label}>{command.label}</span>
					</CommandItem>
				{/each}
			{/snippet}
			{@render group("Actions", actions)}
		{/if}
		{#if visibleNavigation.length > 0}
			{#snippet destinations()}
				{#each visibleNavigation as entry}
					{@render navigationItem(entry)}
				{/each}
			{/snippet}
			{@render group("Go to", destinations)}
		{/if}
	</CommandList>
</CommandDialog>
