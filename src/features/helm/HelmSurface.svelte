<script module lang="ts">
	const loadReleaseActions = () => import("@/features/helm-operations/HelmReleaseActions.svelte");
</script>

<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import DeferredSurface from "@/components/DeferredSurface.svelte";
	import { queryKeys } from "@/lib/queryKeys";
	import {
		createTauriClient,
		getHelmReleaseDetails,
		getHelmReleaseReconciliation,
		listHelmReleases,
	} from "@/lib/tauri";
	import type {
		HelmReconciliationResource,
		HelmReleaseDetails,
		HelmReleaseList,
		HelmReleaseReconciliation,
		HelmReleaseSummary,
	} from "@/lib/types";
	import type { PathStateTargetRef } from "@/lib/path-state";
	import { type SavedWorkspace, workspaceScopeContexts } from "@/lib/workspace-model";
	import {
		findHelmReleaseTarget,
		helmReconciliationStatusTone,
		helmReleaseKey,
		helmStatusTone,
		sortHelmReconciliationResources,
	} from "./helpers";
	import HelmView from "./HelmView.svelte";
	import {
		buildHelmReleaseState,
		resolveHelmNamespace,
		resolveTargetHelmRelease,
		selectedHelmReleaseExists,
		selectedHelmReleasePath,
	} from "./surfaceState";

	let {
		workspace,
		sourceReady,
		kubeconfigSourceKey,
		targetHelmRelease = null,
		helmContext = null,
		helmSearch = $bindable(""),
		selectedHelmRelease = $bindable(null),
		onTargetHelmReleaseResolved = () => {},
		onInstallChart,
		onOpenResources,
	}: {
		workspace: SavedWorkspace;
		sourceReady: boolean;
		kubeconfigSourceKey?: string;
		targetHelmRelease?: PathStateTargetRef | null;
		helmContext?: string | null;
		helmSearch?: string;
		selectedHelmRelease?: HelmReleaseSummary | null;
		onTargetHelmReleaseResolved?: () => void;
		onInstallChart: () => void;
		onOpenResources: (namespace?: string | string[], initialSearch?: string) => void;
	} = $props();

	const client = createTauriClient();
	let helmNamespace = $state<string | null>(null);
	const workspaceContexts = $derived(workspaceScopeContexts(workspace.scope));
	// A release opened from another workspace context reads that context; any
	// other value, such as one restored after the workspace changed, falls back.
	const context = $derived(
		helmContext && workspaceContexts.includes(helmContext) ? helmContext : workspace.scope.clusterContext,
	);
	const helmQuery = createQuery<HelmReleaseList>(() => ({
		queryKey: queryKeys.helmReleases(context, kubeconfigSourceKey),
		queryFn: () => listHelmReleases(client, context, kubeconfigSourceKey),
		enabled: sourceReady,
		staleTime: 15_000,
	}));
	const selectedHelmReleaseKey = $derived(
		selectedHelmRelease ? helmReleaseKey(selectedHelmRelease) : "",
	);
	const helmDetailsQuery = createQuery<HelmReleaseDetails>(() => ({
		queryKey: selectedHelmRelease
			? queryKeys.helmReleaseDetails(
					selectedHelmRelease.cluster,
					selectedHelmRelease.namespace,
					selectedHelmRelease.storageKind,
					selectedHelmRelease.storageName,
					kubeconfigSourceKey,
					"kubectl",
					"yaml",
				)
			: queryKeys.idle("helm-release-details"),
		queryFn: () => {
			if (!selectedHelmRelease) throw new Error("Helm release selection is required.");
			return getHelmReleaseDetails(
				client,
				selectedHelmRelease,
				kubeconfigSourceKey,
				"kubectl",
				"yaml",
			);
		},
		enabled: sourceReady && Boolean(selectedHelmRelease),
		staleTime: 15_000,
	}));
	const helmReconciliationQuery = createQuery<HelmReleaseReconciliation>(() => ({
		queryKey: selectedHelmRelease
			? queryKeys.helmReleaseReconciliation(
					selectedHelmRelease.cluster,
					selectedHelmRelease.namespace,
					selectedHelmRelease.storageKind,
					selectedHelmRelease.storageName,
					kubeconfigSourceKey,
				)
			: queryKeys.idle("helm-release-reconciliation"),
		queryFn: () => {
			if (!selectedHelmRelease) throw new Error("Helm release selection is required.");
			return getHelmReleaseReconciliation(
				client,
				selectedHelmRelease,
				kubeconfigSourceKey,
			);
		},
		enabled: sourceReady && Boolean(selectedHelmRelease),
		staleTime: 30_000,
	}));
	const helmReleases = $derived(helmQuery.data?.releases);
	const activeHelmNamespace = $derived(
		resolveHelmNamespace(helmReleases ?? [], helmNamespace),
	);
	const releaseState = $derived(
		buildHelmReleaseState(helmReleases ?? [], helmSearch, activeHelmNamespace),
	);
	const helmReconciliationRows = $derived(
		sortHelmReconciliationResources(helmReconciliationQuery.data?.resources ?? []),
	);

	$effect(() => {
		if (helmNamespace !== activeHelmNamespace) helmNamespace = activeHelmNamespace;
		// A release from another context closes as soon as the page changes context,
		// not after the new list loads, so a failed read cannot leave it shown.
		if (selectedHelmRelease && selectedHelmRelease.cluster !== context) selectedHelmRelease = null;
		const target = resolveTargetHelmRelease(helmReleases, targetHelmRelease);
		if (target) {
			helmNamespace = target.namespace;
			selectedHelmRelease = target;
			onTargetHelmReleaseResolved();
			return;
		}
		if (helmReleases && !selectedHelmReleaseExists(helmReleases, selectedHelmRelease)) {
			// Every revision has its own storage object, so an upgraded release is found by its name.
			selectedHelmRelease = findHelmReleaseTarget(helmReleases, selectedHelmReleasePath(selectedHelmRelease));
		}
	});

	function readReleaseAgain() {
		void helmQuery.refetch();
		if (!selectedHelmRelease) return;
		void helmDetailsQuery.refetch();
		void helmReconciliationQuery.refetch();
	}

	function selectHelmNamespace(namespace: string | null) {
		helmNamespace = namespace;
		if (namespace && selectedHelmRelease?.namespace !== namespace) {
			selectedHelmRelease = null;
		}
	}

	function helmStatusVariant(status: string | undefined) {
		return helmStatusTone(status) === "error" ? "destructive" : "outline";
	}

	function helmReconciliationSource(resource: HelmReconciliationResource): string {
		if (resource.inManifest && resource.liveResource) return "Manifest + live";
		if (resource.inManifest) return "Manifest";
		if (resource.liveResource) return "Live label";
		return "-";
	}

	function helmReconciliationClass(status: HelmReconciliationResource["status"]) {
		const tone = helmReconciliationStatusTone(status);
		if (tone === "success") return "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300";
		if (tone === "warning") return "border-amber-500/40 bg-amber-500/10 text-amber-700 dark:text-amber-300";
		if (tone === "error") return "border-destructive/40 bg-destructive/10 text-destructive";
		return "";
	}
</script>

{#snippet releaseOperations(release: HelmReleaseSummary)}
	{#key `${selectedHelmReleaseKey}:${kubeconfigSourceKey ?? ""}`}
		<DeferredSurface load={loadReleaseActions} label="release operations">
			{#snippet children(HelmReleaseActions)}
				<HelmReleaseActions {client} context={release.cluster} kubeconfigEnvVar={kubeconfigSourceKey} {release} ready={sourceReady}
					onReleaseChange={readReleaseAgain} />
			{/snippet}
		</DeferredSurface>
	{/key}
{/snippet}

<HelmView
	{onInstallChart}
	{releaseOperations}
	context={workspaceContexts.length > 1 ? context : null}
	list={{
		query: helmQuery,
		groups: releaseState.groups,
		filtered: releaseState.filtered,
		activeNamespace: activeHelmNamespace,
		selectNamespace: selectHelmNamespace,
		search: helmSearch,
		setSearch: (search) => (helmSearch = search),
		selected: selectedHelmRelease,
		selectedKey: selectedHelmReleaseKey,
		select: (release) => (selectedHelmRelease = release),
	}}
	details={{ query: helmDetailsQuery }}
	reconciliation={{
		query: helmReconciliationQuery,
		rows: helmReconciliationRows,
		classFor: helmReconciliationClass,
		sourceFor: helmReconciliationSource,
	}}
	actions={{
		openResources: onOpenResources,
		statusVariant: helmStatusVariant,
	}}
/>
