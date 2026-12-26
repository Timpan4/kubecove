<script lang="ts">
	import { Layers, Link2 } from "lucide-svelte";
	import ResourceLiveStatusMenu from "@/components/ResourceLiveStatusMenu.svelte";
	import { Button } from "@/components/ui/svelte";
	import { ARGO_APPLICATION_API_VERSION, argoApplicationWatchKey } from "@/lib/argo-application-inspection";
	import { listReadVersions } from "@/lib/live-view-refresh";
	import { liveViewRefresh } from "@/lib/live-view-refresh.svelte";
	import { createQueries, createQuery, useQueryClient } from "@tanstack/svelte-query";
	import { NewDefinition } from "@/features/gitops-definitions";
	import type { HealthFilter } from "@/features/resources";
	import type { PathStateDetailTab, PathStateTargetRef } from "@/lib/path-state";
	import { queryKeys, queryMatchers } from "@/lib/queryKeys";
	import {
		createTauriClient,
		detectArgoCD,
		detectFlux,
		listNamespaces,
		listArgoApplicationSets,
		listArgoApplications,
		listArgoAppProjects,
		listFluxResources,
	} from "@/lib/tauri";
	import type {
		ArgoApplicationSetSummary,
		ArgoApplicationSummary,
		ArgoAppProjectSummary,
		ResourceSummary,
		VersionedList,
	} from "@/lib/types";
	import type { TreeNodeId } from "@/lib/tree-nav";
	import type { SavedWorkspace } from "@/lib/workspace-model";
	import { argoTrackingKey, getArgoOperationTracker } from "./argo-operation-tracker";
	import ArgoConnectionDialog from "./ArgoConnectionDialog.svelte";
	import { DELIVERIES_LABEL } from "./gitops-nav";
	import GitOpsControllerHealth from "./GitOpsControllerHealth.svelte";
	import GitOpsView from "./GitOpsView.svelte";
	import {
		buildGitOpsRailItems,
		buildGitOpsSelections,
		buildGitOpsTable,
		gitOpsActiveRailKey,
		gitOpsSelectionKey,
		gitOpsUnavailableProvider,
		type GitOpsSelection,
	} from "./surfaceModel";
	import type { GitOpsTrackedRequest } from "./surfacePresentation";
	import { buildGitOpsReadState } from "./surfaceState";
	import {
		argoApplicationResourceNavigation,
		resolveTargetGitOpsSelection,
	} from "./surfaceSelection";

	let {
		workspace,
		sourceReady,
		kubeconfigSourceKey,
		selectedNode,
		targetGitOpsApplication = null,
		selectedGitOpsItem = $bindable(null),
		onTargetGitOpsApplicationResolved = () => {},
		onOpenResources,
		onResourceInspect,
		focusDeliveries = false,
		onOpenDeliveries,
	}: {
		workspace: SavedWorkspace;
		sourceReady: boolean;
		kubeconfigSourceKey?: string;
		selectedNode: TreeNodeId | null;
		targetGitOpsApplication?: PathStateTargetRef | null;
		selectedGitOpsItem?: GitOpsSelection | null;
		onTargetGitOpsApplicationResolved?: () => void;
		onOpenResources: (
			namespace?: string | string[],
			initialSearch?: string,
			initialGitOpsFilter?: string,
			initialHealthFilter?: HealthFilter,
			gitOpsFocusApplication?: ArgoApplicationSummary | null,
		) => void;
		onResourceInspect: (resource: ResourceSummary, detailTab?: PathStateDetailTab) => void;
		/** The user came back from a page inside GitOps whose opener is gone. */
		focusDeliveries?: boolean;
		onOpenDeliveries: () => void;
	} = $props();

	const client = createTauriClient();
	const queryClient = useQueryClient();
	const tracker = getArgoOperationTracker(queryClient);
	function trackedRequest(selection: GitOpsSelection): GitOpsTrackedRequest | null {
		if (selection.type !== "argoApp") return null;
		const operation = $tracker.get(argoTrackingKey({ name: selection.item.name, namespace: selection.item.namespace, context, workspaceId: workspace.id }, kubeconfigSourceKey));
		if (!operation) return null;
		const action = operation.request.action === "hardRefresh" ? "Hard refresh" : operation.request.action === "sync" ? "Sync" : "Refresh";
		return { label: `${action}: ${operation.phase}`, busy: operation.busy };
	}
	const context = $derived(workspace.scope.clusterContext);
	let argoConnectionOpen = $state(false);

	const namespacesQuery = createQuery(() => ({
		queryKey: queryKeys.namespaces(context, kubeconfigSourceKey),
		queryFn: () => listNamespaces(client, context, kubeconfigSourceKey),
		enabled: sourceReady,
		retry: false,
	}));
	const argoDetectionQuery = createQuery<boolean>(() => ({
		queryKey: queryKeys.argoDetect(context, kubeconfigSourceKey),
		queryFn: () => detectArgoCD(client, context, kubeconfigSourceKey),
		enabled: sourceReady && !namespacesQuery.isPending,
		staleTime: 60_000,
	}));
	const fluxDetectionQuery = createQuery(() => ({
		queryKey: queryKeys.fluxDetect(context, kubeconfigSourceKey),
		queryFn: () => detectFlux(client, context, kubeconfigSourceKey),
		enabled: sourceReady && !namespacesQuery.isPending,
		staleTime: 60_000,
	}));
	const argoKind = (kind: string, plural: string) => ({
		resourceKind: { kind, apiVersion: ARGO_APPLICATION_API_VERSION, plural, namespaced: true },
	});
	const live = liveViewRefresh(client, () => {
		if (!sourceReady) return null;
		const argo = argoDetectionQuery.data === true;
		const apps = argoApplicationWatchKey();
		const appSets = argoKind("ApplicationSet", "applicationsets");
		const projects = argoKind("AppProject", "appprojects");
		// Each watch starts at the list version of the rows the page shows for its kind.
		const flux = (fluxDetectionQuery.data?.kinds ?? []).map((kind, index) => {
			const key = { resourceKind: kind };
			return {
				keys: [key],
				match: queryMatchers.exact(queryKeys.fluxResources(context, kind, kubeconfigSourceKey)),
				versions: listReadVersions(key, fluxResourceQueries[index] ?? { isPending: true }),
			};
		});
		return {
			clusterContext: context,
			kubeconfigSourceKey,
			namespaces: [],
			refreshScope: "view",
			keys: [...(argo ? [apps, appSets, projects] : []), ...flux.flatMap((read) => read.keys)],
			reads: [
				...(argo ? [
					// The workspace Argo operation monitor keeps the Application list fresh across navigation.
					{ keys: [apps], match: queryMatchers.exact(queryKeys.argoApps(context, kubeconfigSourceKey)), refetch: false, versions: listReadVersions(apps, argoAppsQuery) },
					{ keys: [appSets], match: queryMatchers.exact(queryKeys.argoAppSets(context, kubeconfigSourceKey)), versions: listReadVersions(appSets, argoAppSetsQuery) },
					{ keys: [projects], match: queryMatchers.exact(queryKeys.argoAppProjects(context, kubeconfigSourceKey)), versions: listReadVersions(projects, argoProjectsQuery) },
				] : []),
				...flux,
			],
		};
	});
	const argoAppsQuery = createQuery<VersionedList<ArgoApplicationSummary>>(() => ({
		queryKey: queryKeys.argoApps(context, kubeconfigSourceKey),
		queryFn: () => listArgoApplications(client, context, kubeconfigSourceKey),
		enabled: sourceReady && argoDetectionQuery.data === true,
		staleTime: 15_000,
	}));
	const argoAppSetsQuery = createQuery<VersionedList<ArgoApplicationSetSummary>>(() => ({
		queryKey: queryKeys.argoAppSets(context, kubeconfigSourceKey),
		queryFn: () => listArgoApplicationSets(client, context, kubeconfigSourceKey),
		enabled: sourceReady && argoDetectionQuery.data === true,
		staleTime: 15_000,
	}));
	const argoProjectsQuery = createQuery<VersionedList<ArgoAppProjectSummary>>(() => ({
		queryKey: queryKeys.argoAppProjects(context, kubeconfigSourceKey),
		queryFn: () => listArgoAppProjects(client, context, kubeconfigSourceKey),
		enabled: sourceReady && argoDetectionQuery.data === true,
		staleTime: 15_000,
	}));
	const fluxResourceQueries = createQueries(() => ({
		queries: (fluxDetectionQuery.data?.kinds ?? []).map((kind) => ({
			queryKey: queryKeys.fluxResources(context, kind, kubeconfigSourceKey),
			queryFn: () => listFluxResources(client, context, kind, kubeconfigSourceKey),
			enabled: sourceReady && fluxDetectionQuery.data?.detected === true,
			staleTime: 15_000,
		})),
	}));
	const readState = $derived(buildGitOpsReadState({
		argoDetection: argoDetectionQuery,
		fluxDetection: fluxDetectionQuery,
		argoApps: argoAppsQuery,
		argoAppSets: argoAppSetsQuery,
		argoProjects: argoProjectsQuery,
		fluxResources: fluxResourceQueries,
	}));
	const gitOpsQuery = $derived(readState.query);
	const gitOpsProviderError = $derived(readState.providerError);
	const gitOpsListError = $derived(readState.listError);
	const gitOpsData = $derived(readState.query.data);
	const gitOpsTable = $derived(gitOpsData ? buildGitOpsTable(gitOpsData, selectedNode) : null);
	const unavailableProvider = $derived(
		gitOpsData ? gitOpsUnavailableProvider(gitOpsData, selectedNode) : null,
	);
	const selections = $derived(gitOpsData ? buildGitOpsSelections(gitOpsData, selectedNode) : []);
	const railItems = $derived(gitOpsData ? buildGitOpsRailItems(gitOpsData) : []);
	const activeRailKey = $derived(gitOpsData ? gitOpsActiveRailKey(gitOpsData, selectedNode) : "");
	// With neither provider detected, both panels explain what was read.
	const controllerProviders = $derived<("argo" | "flux")[]>(
		gitOpsData && !gitOpsData.argoDetected && !gitOpsData.fluxDetected
			? ["argo", "flux"]
			: [activeRailKey.startsWith("flux:") ? "flux" : "argo"],
	);
	const selectedGitOpsItemKey = $derived(
		selectedGitOpsItem ? gitOpsSelectionKey(selectedGitOpsItem) : "",
	);

	$effect(() => {
		const target = resolveTargetGitOpsSelection(
			selections,
			targetGitOpsApplication,
			Boolean(gitOpsData),
		);
		if (target.selection) {
			selectedGitOpsItem = target.selection;
			onTargetGitOpsApplicationResolved();
			return;
		}
		if (target.shouldResolve) onTargetGitOpsApplicationResolved();
		if (
			selectedGitOpsItem &&
			!selections.some((item) => gitOpsSelectionKey(item) === selectedGitOpsItemKey)
		) {
			selectedGitOpsItem = null;
		}
	});

	function openSelectedArgoApplicationResources(selectionOverride?: GitOpsSelection) {
		const selection = selectionOverride ?? selectedGitOpsItem;
		if (!selection) return;
		const navigation = argoApplicationResourceNavigation(selection);
		if (!navigation) return;
		onOpenResources(
			navigation.namespaces,
			"",
			navigation.gitOpsFilter,
			navigation.healthFilter,
			navigation.focusApplication,
		);
	}
	function gitOpsStatusClass(status: string | null | undefined) {
		if (status === "Synced" || status === "Healthy") {
			return "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300";
		}
		if (status === "Degraded" || status === "Missing") {
			return "border-destructive/40 bg-destructive/10 text-destructive";
		}
		if (status === "OutOfSync" || status === "Progressing" || status === "Unknown") {
			return "border-amber-500/40 bg-amber-500/10 text-amber-700 dark:text-amber-300";
		}
		return "";
	}
</script>

{#snippet refreshControls()}
	<Button type="button" variant="outline" size="sm" onclick={onOpenDeliveries} {@attach focusDeliveries && ((button: HTMLButtonElement) => button.focus())}>
		<Layers data-icon="inline-start" />{DELIVERIES_LABEL}
	</Button>
	{#if (gitOpsData?.argoDetected || gitOpsData?.fluxDetected) && !unavailableProvider}<NewDefinition {client} {context} kubeconfigEnvVar={kubeconfigSourceKey} workspaceId={workspace.id} provider={activeRailKey.startsWith("flux:") ? "flux" : "argo"} ready={sourceReady} onOpenResource={onResourceInspect} />{/if}
	{#key live.key}
		<ResourceLiveStatusMenu {live} disabled={!sourceReady} />
	{/key}
	{#if argoDetectionQuery.data === true}
		<Button type="button" variant="outline" size="sm" onclick={() => (argoConnectionOpen = true)}>
			<Link2 data-icon="inline-start" />Argo CD connection
		</Button>
	{/if}
{/snippet}
{#snippet controllerHealth()}
	<GitOpsControllerHealth
		{client}
		{context}
		namespaces={workspace.scope.namespaces}
		{kubeconfigSourceKey}
		enabled={sourceReady}
		providers={controllerProviders}
		{onResourceInspect}
	/>
{/snippet}
{#if argoDetectionQuery.data === true}
	<ArgoConnectionDialog
		bind:open={argoConnectionOpen}
		scope={{ clusterContext: context, workspaceId: workspace.id, kubeconfigSourceKey }}
		workspaceName={workspace.name}
	/>
{/if}
<GitOpsView
	{refreshControls}
	{controllerHealth}
	{gitOpsQuery}
	{gitOpsProviderError}
	{gitOpsListError}
	gitOpsUnavailableProvider={unavailableProvider}
	{gitOpsTable}
	gitOpsSelections={selections}
	gitOpsRailItems={railItems}
	gitOpsActiveRailKey={activeRailKey}
	bind:selectedGitOpsItem
	{selectedGitOpsItemKey}
	{openSelectedArgoApplicationResources}
	{onResourceInspect}
	{gitOpsStatusClass}
	{trackedRequest}
/>
