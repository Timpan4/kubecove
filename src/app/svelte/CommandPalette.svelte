<script lang="ts">
	import { createQuery, skipToken, useQueryClient } from "@tanstack/svelte-query";
	import { onMount } from "svelte";
	import PaletteDialog from "@/features/command-palette/PaletteDialog.svelte";
	import {
		commandResult, namespaceResult, navigationResult, resourceResult, type PaletteFilter, type Category, type Result,
	} from "@/features/command-palette/presentation";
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
	import { namedViewActions, namedViewResults, namesView, viewsFirst } from "@/features/command-palette/named-views";
	import type { NamedViewsController } from "@/features/named-views/namedViews.svelte";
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
	namedViews,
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
	namedViews: NamedViewsController;
	onClusterChange: (context: string) => void;
	onNodeSelect: (id: TreeNodeId) => void;
	onResourceSelect: (resource: ResourceSummary, id: TreeNodeId) => void;
	onOpenLauncher: () => void;
	onToggleSettings: () => void;
} = $props();

	const client = createTauriClient();
	const queryClient = useQueryClient();
	let query = $state("");
	let filter = $state<PaletteFilter>("All");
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
		filter === "Namespaces" || (filter === "All" && hasQuery)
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
		filter === "Resources" || (filter === "All" && hasQuery)
			? filterResourceSearchIndex(resourceSearchIndex, query, "", RESOURCE_RESULT_CAP)
			: [],
	);
	const groups = $derived.by(() => {
		const groups: { category: Category; items: Result[] }[] = [];
		if (!open) return groups;
		const context = workspace.scope.clusterContext;
		if (visibleResources.length) {
			groups.push({ category: "Resources", items: visibleResources.map((row) => resourceResult(row, () => selectResource(row))) });
		}
		if (visibleNamespaces.length) {
			groups.push({ category: "Namespaces", items: visibleNamespaces.map((ns) => namespaceResult(ns, context, () => selectNamespace(ns))) });
		}
		const destination = (entry: PaletteNavigationEntry) => navigationResult(entry, context, () => selectNavigation(entry));
		if (filter === "Actions" || filter === "All") {
			const items = visibleCommands.map((command) =>
				commandResult(command, context, workspaceReadContext.clusterContexts, () => selectCommand(command)));
			items.push(...namedViewActions(query, () => { close(); namedViews.show(); }));
			for (const entry of headerActions.toReversed()) items.push(destination(entry));
			if (items.length) groups.push({ category: "Actions", items });
		}
		if (filter === "Views" || filter === "All") {
			const items = namedViewResults(namedViews.views, query, (view) => { close(); namedViews.openView(view); });
			for (const entry of visibleNavigation) items.push(destination(entry));
			if (items.length) groups.push({ category: "Views", items });
		}
		return namesView(namedViews.views, query) ? viewsFirst(groups) : groups;
	});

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
		filter = "All";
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

{#if open}
	<PaletteDialog
		{groups}
		bind:query
		bind:filter
		context={workspace.scope.clusterContext}
		{close}
	/>
{/if}
