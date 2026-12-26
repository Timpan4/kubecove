<script lang="ts">
	import ResourceFact from "@/components/design/ResourceFact.svelte";
	import { argoOperationFor, getArgoOperationTracker, argoTrackingKey } from "./argo-operation-tracker";
	import { argoOperationProgress } from "./argo-operation-progress";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import ArgoApplicationDelivery from "./ArgoApplicationDelivery.svelte";
	import { argoBooleanAt as booleanAt, argoStatusValue as statusValue, argoStringAt as stringAt } from "./argo-application-display";
	import ArgoApplicationConnection from "./ArgoApplicationConnection.svelte";
	import ArgoOperationReview from "./ArgoOperationReview.svelte";
	import { createArgoReviewGate } from "./argo-operation-review";
	import ArgoOperationProgress from "./ArgoOperationProgress.svelte";
	import ArgoRecordedOperation from "./ArgoRecordedOperation.svelte";
	import RecoveryPanel from "./recovery/RecoveryPanel.svelte";
	import { recoveryWorkload, takeRecoveryOrigin } from "./recovery/recovery-origin";
	import { getRecoveryTracker, recoveryFor } from "./recovery/recovery-tracker";
	import ArgoReconciliationPane from "./ArgoReconciliationPane.svelte";
	import { useQueryClient } from "@tanstack/svelte-query";
	import {
		ChevronDown,
		CircleDot,
		RefreshCw,
		RotateCcw,
		TriangleAlert,
	} from "lucide-svelte";
	import HealthAssessmentBadge from "@/components/HealthAssessmentBadge.svelte";
	import OperationScopeCard from "@/components/OperationScopeCard.svelte";
	import {
		Alert,
		AlertDescription,
		AlertTitle,
		Badge,
		Button,
		Checkbox,
		Dialog,
		DialogContent,
		DialogDescription,
		DialogHeader,
		DialogTitle,
		Field,
		FieldLabel,
		Input,
		Popover,
		PopoverContent,
		PopoverTrigger,
		Spinner,
		buttonClass,
	} from "@/components/ui/svelte";
	import { applicationSpecFromYaml, argoHasSeveralSources } from "./argo-application-yaml";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { argoApplicationRef } from "@/lib/argo-application-inspection";
	import { argoApplicationInspection } from "@/lib/argo-application-inspection.svelte";
	import { untrack } from "svelte";
	import type { DeliveryObjectRef } from "@/lib/delivery-types";
	import { createTauriClient } from "@/lib/tauri";
	import type {
		ArgoApplicationRef,
		ArgoApplicationSummary,
		ArgoManagedResource,
		ArgoOperationAction,
		ArgoOperationPreflight,
		ArgoOperationRequest,
		ResourceDetailsFull,
		ResourceSummary,
	} from "@/lib/types";
	import type { WorkspaceReadContext } from "@/lib/workspaceReadContext";
	import {
		argoOperationAvailability,
		argoOperationBlocker,
		argoOperationTarget,
	} from "./argo-operation-presentation";
	import {
		applyArgoSyncDefaults,
		argoHistoryKey,
		argoResourceCounts,
		argoSyncNeedsConfirmation,
		defaultArgoSyncSettings,
		preserveArgoHistorySelection,
		withArgoSyncSettings,
		type ArgoSyncSettings,
	} from "./argo-workspace-model";

	let {
		resourceSummary,
		applicationSummary = null,
		applicationDetails = null,
		workspaceReadContext: workspace,
		active,
	}: {
		resourceSummary: ResourceSummary;
		applicationSummary?: ArgoApplicationSummary | null;
		applicationDetails?: ResourceDetailsFull | null;
		workspaceReadContext: WorkspaceReadContext;
		active: boolean;
	} = $props();

	const client = createTauriClient();
	const queryClient = useQueryClient();
	const tracker = getArgoOperationTracker(queryClient);
	const recovery = getRecoveryTracker(queryClient);

	// A delivery list or resource table can open an Application of another workspace context. Reads
	// and operations go to the cluster it is in, never to one with the same name in the primary.
	const clusterContext = $derived(resourceSummary.cluster);
	const inPrimaryContext = $derived(clusterContext === workspace.clusterContext);
	const workspaceReadContext = $derived(inPrimaryContext ? workspace : { ...workspace, clusterContext });
	const workspaceId = $derived(workspaceReadContext.workspaceId);
	const kubeconfigEnvVar = $derived(workspaceReadContext.kubeconfigSourceKey);
	const matchingSummary = $derived(
		applicationSummary &&
			applicationSummary.cluster === clusterContext &&
			applicationSummary.name === resourceSummary.name &&
			(applicationSummary.namespace ?? "") === (resourceSummary.namespace ?? "")
			? applicationSummary
			: null,
	);
	const applicationRequest = $derived(
		argoApplicationRef(workspaceReadContext, {
			name: resourceSummary.name,
			namespace: resourceSummary.namespace,
			project: matchingSummary?.project,
			resourceVersion: matchingSummary?.resourceVersion,
			uid: matchingSummary?.uid,
			apiVersion: resourceSummary.apiVersion,
		}),
	);
	const trackingKey = $derived(argoTrackingKey(applicationRequest, kubeconfigEnvVar));

	let selectedHistoryKey = $state<string | null>(null);
	let rollbackHistoryId = $state<number | null>(null);
	let refreshMenuOpen = $state(false);
	let syncMenuOpen = $state(false);
	let advancedSync = $state<ArgoSyncSettings>({ ...defaultArgoSyncSettings });
	let appliedSyncDefaults = $state<ArgoSyncSettings>({ ...defaultArgoSyncSettings });
	let appliedSyncDefaultsKey = $state("");
	let confirmationName = $state("");
	// The advanced-sync confirmation is open exactly while a sync waits for it.
	let pendingSync = $state<ArgoSyncSettings | null>(null);
	const confirmationOpen = $derived(pendingSync !== null);
	let appliedScopeKey = $state("");

	const inspection = argoApplicationInspection(client, () => ({
		readContext: workspaceReadContext,
		application: applicationRequest,
		enabled: active,
		kubernetesOnly: !inPrimaryContext,
	}));
	const snapshot = $derived(inspection.current.data);
	// A result belongs to the object it was read for, not to one that took its name.
	const liveUid = $derived(snapshot?.application.uid ?? applicationRequest.uid);
	const trackedRecovery = $derived(recoveryFor($recovery.get(trackingKey), liveUid));
	const trackedOperation = $derived(argoOperationFor($tracker.get(trackingKey), liveUid));
	const operationPhase = $derived(trackedOperation?.phase === "pending" ? "refreshing" : trackedOperation?.phase ?? "idle");
	const operationError = $derived(trackedOperation?.error ?? null);
	const unconfirmed = $derived(trackedOperation?.phase === "unconfirmed");
	const awaitingAnswer = $derived(unconfirmed && Boolean(trackedOperation?.busy || trackedRecovery?.blocking));
	const operationMessage = $derived(awaitingAnswer ? "Waiting to see whether Argo CD stored the operation." : trackedOperation?.message ?? null);
	const observationPending = $derived(unconfirmed || trackedOperation?.phase === "unknown");
	// The running operation can be the lost one, so only a lost termination blocks another.
	const terminating = $derived(trackedOperation?.request.action === "terminate" && (awaitingAnswer || ["pending", "unknown"].includes(trackedOperation.phase)));
	const requesting = $derived(["authorizing", "submitting"].includes(trackedOperation?.phase ?? "") || terminating);
	const lastOperationRequest = $derived(trackedOperation?.request ?? null);
	const connectionPolicy = $derived(inspection.current.choice);
	const transport = $derived(connectionPolicy.transport);
	const connectionId = $derived(connectionPolicy.connectionId ?? "");
	const connectionReady = $derived(inspection.current.ready);
	const selectedStatus = $derived(inspection.current.selectedStatus);
	const application = $derived<ArgoApplicationRef>({
		...applicationRequest,
		...snapshot?.application,
		context: clusterContext,
		workspaceId,
	});
	const managedResources = $derived(snapshot?.resources ?? []);
	const scopeKey = $derived(
		[
			clusterContext,
			workspaceId,
			kubeconfigEnvVar ?? "",
			resourceSummary.namespace ?? "",
			resourceSummary.name,
			applicationRequest.uid ?? "",
		].join(":"),
	);
	const selectedHistory = $derived(
		(snapshot?.history ?? []).find(
			(entry) => argoHistoryKey(application, entry) === selectedHistoryKey,
		) ?? snapshot?.history[0] ?? null,
	);
	const counts = $derived(argoResourceCounts(managedResources));
	const healthStatus = $derived(
		statusValue(snapshot?.status, "health", "status") ??
			matchingSummary?.healthStatus ??
			resourceSummary.status ??
			"Unknown",
	);
	const syncStatus = $derived(
		statusValue(snapshot?.status, "sync", "status") ??
			matchingSummary?.syncStatus ??
			"Unknown",
	);
	const healthAssessment = $derived(
		matchingSummary?.healthAssessment ?? resourceSummary.healthAssessment,
	);
	const resolvedRevision = $derived(
		statusValue(snapshot?.status, "sync", "revision") ??
			matchingSummary?.sources?.[0]?.resolvedRevision ??
			selectedHistory?.revision ??
			matchingSummary?.sourceRevision ??
			"Revision unavailable",
	);
	const operationStateMessage = $derived(
		statusValue(snapshot?.operationState, "phase") ??
			statusValue(snapshot?.operationState, "message"),
	);
	const conditionRows = $derived(
		(snapshot?.conditions ?? []).flatMap((condition) => {
			const type = statusValue(condition, "type");
			const message = statusValue(condition, "message");
			return type || message ? [{ type: type ?? "Application condition", message: message ?? "No condition detail reported." }] : [];
		}),
	);
	const applicationSpec = $derived(applicationSpecFromYaml(applicationDetails?.yaml));
	const primarySource = $derived(matchingSummary?.sources?.[0] ?? null);
	const configuredRevision = $derived(
		primarySource?.targetRevision ??
			matchingSummary?.sourceRevision ??
			stringAt(applicationSpec, "source", "targetRevision") ??
			stringAt(applicationSpec, "sources", "0", "targetRevision") ??
			"Revision unavailable",
	);
	const fieldId = $props.id();
	const severalSources = $derived(argoHasSeveralSources(applicationSpec));
	const defaultRevision = $derived(severalSources ? "Each source's own revision" : configuredRevision);
	const applicationSyncDefaults = $derived<ArgoSyncSettings>({
		revision: "",
		prune: booleanAt(applicationSpec, "syncPolicy", "automated", "prune") ?? false,
		dryRun: false,
		replace: false,
	});
	const loading = $derived(inspection.current.loading);
	const loadingIndicator = loadingDelay(() => loading);
	const dataError = $derived(inspection.current.error);
	const busy = $derived(
		Boolean(trackedOperation?.busy || trackedRecovery?.blocking || (snapshot && (argoOperationProgress(snapshot).active || snapshot.refreshRequested))),
	);
	const operationTarget = $derived(
		argoOperationTarget(resourceSummary, clusterContext, transport),
	);
	const operationAvailability = $derived(argoOperationAvailability({
		sourceReady: workspaceReadContext.sourceReady,
		connectionReady,
		transport,
		connected: selectedStatus?.connected === true,
		unavailableReason: selectedStatus?.unavailableReason ?? undefined,
	}));
	const canOperate = $derived(active && operationAvailability.available);
	const operationBlocker = $derived(operationError ? argoOperationBlocker(operationError) : null);

	$effect(() => {
		const nextScopeKey = scopeKey;
		if (appliedScopeKey && appliedScopeKey !== nextScopeKey) {
			selectedHistoryKey = null;
			rollbackHistoryId = null;
			closeSyncConfirmation();
			appliedSyncDefaultsKey = "";
		}
		appliedScopeKey = nextScopeKey;
	});
	$effect(() => {
		const next = preserveArgoHistorySelection(
			application,
			snapshot?.history ?? [],
			selectedHistoryKey,
		);
		if (next !== selectedHistoryKey) selectedHistoryKey = next;
	});
	$effect(() => {
		const next = { ...applicationSyncDefaults };
		const key = JSON.stringify(next);
		if (appliedSyncDefaultsKey !== key) {
			advancedSync = appliedSyncDefaultsKey
				? applyArgoSyncDefaults(advancedSync, appliedSyncDefaults, next)
				: next;
			appliedSyncDefaults = next;
			appliedSyncDefaultsKey = key;
		}
	});

	function operation(action: ArgoOperationAction): ArgoOperationRequest {
		return {
			connectionId: transport === "connected" ? connectionId : null,
			transport,
			application,
			action,
			revision: null,
			resources: [],
			prune: null,
			dryRun: null,
			replace: null,
			historyId: null,
			resourceAction: null,
			resourceActionParameters: null,
			resourceVersion: application.resourceVersion ?? null,
			clusterContext,
			kubeconfigEnvVar,
		};
	}

	let review = $state.raw<ArgoOperationPreflight | null>(null);
	let reviewRecoveryError = $state<string | null>(null);
	/** The workload the user came from, for a recovery that is about it. */
	let originWorkload: DeliveryObjectRef | undefined;
	$effect(() => {
		void scopeKey;
		originWorkload = untrack(() => takeRecoveryOrigin(resourceSummary));
	});
	const reviewGate = () => createArgoReviewGate((next, recoveryError) => {
		review = next;
		reviewRecoveryError = recoveryError;
	});
	let gate = reviewGate();
	const closeOperationReview = (confirmed = false) => gate.answer(confirmed);
	$effect(() => {
		void scopeKey;
		return () => closeOperationReview();
	});
	$effect(() => {
		// Another Application in this detail gets its own gate, so a late review cannot open on it.
		void trackingKey;
		const opened = reviewGate();
		gate = opened;
		return () => opened.close();
	});
	async function executeOperation(requested: ArgoOperationRequest) {
		if (busy && requested.action !== "terminate") return;
		const resource = requested.action === "resourceAction" ? requested.resources?.[0] : undefined;
		await tracker.run(requested, {
			workload: resource ? managedWorkload(resource) : originWorkload,
			confirm: gate.ask,
		});
	}

	function managedWorkload({ group, version, kind, namespace, name }: ArgoManagedResource) {
		if (!kind || !name) return undefined;
		return recoveryWorkload({ cluster: clusterContext, apiVersion: group ? `${group}/${version}` : version ?? undefined, kind, namespace, name });
	}

	function reviewResourceAction({ group, version, kind, namespace, name }: ArgoManagedResource, action: string, parameters: Record<string, string>) {
		void executeOperation({
			...operation("resourceAction"),
			resources: [{ group, version, kind, namespace, name }],
			resourceAction: action,
			resourceActionParameters: parameters,
		});
	}

	/** Reads the Application too, so that the rest of the tab agrees with the report. */
	async function checkRecovery() {
		await Promise.all([recovery.check(trackingKey), tracker.observe(trackingKey)]);
	}

	async function retryAcceptedRefresh() {
		await Promise.all([tracker.observe(trackingKey), trackedRecovery?.unconfirmed != null && recovery.check(trackingKey)]);
	}

	function refresh(hard = false) {
		refreshMenuOpen = false;
		void executeOperation(operation(hard ? "hardRefresh" : "refresh"));
	}

	function syncWithDefaults() {
		void executeOperation(
			withArgoSyncSettings(operation("sync"), applicationSyncDefaults),
		);
	}

	function selectHistory(value: string) {
		selectedHistoryKey = value;
		rollbackHistoryId = snapshot?.history.find(entry => argoHistoryKey(application, entry) === value)?.id ?? null;
	}

	function rollbackPrevious() {
		const historyId = rollbackHistoryId ?? snapshot?.history[1]?.id;
		if (historyId != null) void executeOperation({ ...operation("rollback"), historyId });
	}

	function requestAdvancedSync() {
		syncMenuOpen = false;
		const requested = { ...advancedSync, revision: severalSources ? "" : advancedSync.revision };
		if (argoSyncNeedsConfirmation(requested, applicationSyncDefaults)) {
			confirmationName = "";
			pendingSync = requested;
			return;
		}
		void executeOperation(withArgoSyncSettings(operation("sync"), requested));
	}

	function closeSyncConfirmation() {
		pendingSync = null;
		confirmationName = "";
	}

	function confirmAdvancedSync() {
		if (!pendingSync || confirmationName !== resourceSummary.name) return;
		const requested = withArgoSyncSettings(operation("sync"), pendingSync);
		closeSyncConfirmation();
		void executeOperation(requested);
	}

	function retryOperation() {
		if (lastOperationRequest && !busy) void executeOperation(lastOperationRequest);
	}


</script>

<div class="@container flex min-h-0 min-w-0 flex-col gap-3 [&_button]:motion-reduce:transition-none" data-active={active}>
	<section class="overflow-hidden rounded-lg border bg-surface-1 shadow-sm">
		<div class="resource-tone-argo-surface p-3">
			<div class="flex flex-wrap items-start justify-between gap-3">
				<div class="min-w-0">
					<div class="flex min-w-0 flex-wrap items-center gap-1.5">
						<h2 class="max-w-full truncate font-heading text-sm font-semibold">{resourceSummary.name}</h2>
						<Badge variant="ghost">
							<CircleDot class="size-2.5 text-primary" />
							{snapshot?.transport === "connected"
								? "Connected Argo CD API"
								: "Kubernetes Application status"}
							{#if snapshot?.provenance} · {snapshot.provenance}{/if}
						</Badge>
					</div>
					<div class="mt-2">
						<HealthAssessmentBadge assessment={healthAssessment} {loading} details />
					</div>
					<div class="mt-2 flex flex-wrap items-center gap-2">
						<span class="text-xs text-muted-foreground">Raw Argo:</span>
						<ResourceFact label={`Health ${healthStatus}`} />
						<ResourceFact label={`Sync ${syncStatus}`} />
						{#if operationStateMessage}<Badge variant="secondary">{operationStateMessage}</Badge>{/if}
					</div>
					<div class="mt-1 max-w-xl text-xs leading-relaxed text-muted-foreground">
						{loadingIndicator.shown ? "Loading Application and managed resources…" : loadingIndicator.active ? "" : `Revision ${resolvedRevision}`}
					</div>
					<OperationScopeCard
						class="mt-3"
						context={operationTarget.context}
						namespace={operationTarget.namespace}
						kind={operationTarget.kind}
						resource={operationTarget.resource}
						operationScope={operationTarget.operationScope}
						transport={operationTarget.transport}
						description={`${operationAvailability.available ? operationAvailability.reason : `Unavailable, ${operationAvailability.blocker}: ${operationAvailability.reason}`} These operations target the Argo CD Application, not a selected managed Kubernetes resource.`}
					/>
				</div>
				<div class="flex max-w-full shrink-0 flex-wrap gap-1.5">
					<Button type="button" size="sm" variant="outline" disabled={busy || !snapshot?.history[1]} onclick={rollbackPrevious}>Rollback</Button>
					<div class="inline-flex shrink-0">
						<Button type="button" size="sm" variant="outline" class="rounded-r-none" disabled={!canOperate || busy} onclick={() => refresh(false)}>
							{#if operationPhase === "refreshing" && lastOperationRequest?.action !== "sync"}<Spinner />{:else}<RefreshCw data-icon="inline-start" />{/if}
							Refresh
						</Button>
						<Popover bind:open={refreshMenuOpen}>
							<PopoverTrigger type="button" class={buttonClass({ variant: "outline", size: "icon-sm", className: "rounded-l-none border-l-0" })} aria-label="Refresh options" disabled={!canOperate || busy}><ChevronDown /></PopoverTrigger>
							<PopoverContent align="end" class="w-64 space-y-2">
								<div class="text-sm font-semibold">Refresh Application</div>
								<div class="text-xs leading-relaxed text-muted-foreground">Normal refresh re-reads Application state. Hard refresh also invalidates Argo CD manifest and repository caches.</div>
								<Button type="button" variant="outline" size="sm" class="w-full" disabled={!canOperate || busy} onclick={() => refresh(true)}><RotateCcw data-icon="inline-start" /> Hard refresh</Button>
							</PopoverContent>
						</Popover>
					</div>
					<div class="inline-flex shrink-0">
						<Button type="button" size="sm" class="rounded-r-none" disabled={!canOperate || busy} onclick={syncWithDefaults}>
							{#if busy && lastOperationRequest?.action === "sync"}<Spinner />{:else}<RotateCcw data-icon="inline-start" />{/if}
							Sync
						</Button>
						<Popover bind:open={syncMenuOpen}>
							<PopoverTrigger type="button" class={buttonClass({ size: "icon-sm", className: "rounded-l-none border-l border-primary-foreground/20" })} aria-label="Sync options" disabled={!canOperate || busy}><ChevronDown /></PopoverTrigger>
							<PopoverContent align="end" class="w-80 max-w-[calc(100vw-2rem)] space-y-3">
								<div><div class="text-sm font-semibold">Sync with options</div><div class="mt-0.5 text-xs leading-relaxed text-muted-foreground">Main Sync uses Application defaults. Choices beyond those defaults require confirmation.</div></div>
								<Field><FieldLabel for="{fieldId}-revision">Revision override</FieldLabel><Input id="{fieldId}-revision" value={severalSources ? "" : advancedSync.revision} placeholder={defaultRevision} disabled={severalSources} oninput={(event: Event) => advancedSync = { ...advancedSync, revision: (event.currentTarget as HTMLInputElement).value }} />{#if severalSources}<p class="text-xs text-muted-foreground">Argo CD ignores a single revision for an Application with several sources.</p>{/if}</Field>
								<div class="grid grid-cols-2 gap-2">
									<label class="flex items-center gap-2 rounded-md border p-2 text-xs"><Checkbox checked={advancedSync.prune} onCheckedChange={(checked) => advancedSync = { ...advancedSync, prune: checked === true }} />Prune</label>
									<label class="flex items-center gap-2 rounded-md border p-2 text-xs"><Checkbox checked={advancedSync.dryRun} onCheckedChange={(checked) => advancedSync = { ...advancedSync, dryRun: checked === true }} />Dry run</label>
									<label class="col-span-2 flex items-center gap-2 rounded-md border p-2 text-xs"><Checkbox checked={advancedSync.replace} onCheckedChange={(checked) => advancedSync = { ...advancedSync, replace: checked === true }} />Replace</label>
								</div>
								<Button type="button" class="w-full" disabled={!canOperate || busy} onclick={requestAdvancedSync}>Sync with these options</Button>
							</PopoverContent>
						</Popover>
					</div>
				</div>
			</div>
			<div class="mt-3 grid grid-cols-3 gap-px overflow-hidden rounded-md border bg-border">
				{@render SignalCard(counts.needsSync, "Out of sync", "Needs reconciliation")}
				{@render SignalCard(counts.degraded + counts.progressing, "Needs attention", "Health is not settled")}
				{@render SignalCard(counts.prune, "Prune", "No longer in target")}
			</div>
		</div>
	</section>

	{#if snapshot?.connectedFallback}
		<Alert>
			<AlertTitle>Connected inspection unavailable</AlertTitle>
			<AlertDescription>
				Kubernetes fallback snapshot shown. Connected
				{snapshot.connectedFallback.failure.kind}:
				{snapshot.connectedFallback.failure.message}. Kubernetes watch keeps this snapshot fresh.
			</AlertDescription>
		</Alert>
	{/if}

	{#if review?.reviewedRequest}
		<ArgoOperationReview {review} request={review.reviewedRequest} recoveryError={reviewRecoveryError} onClose={closeOperationReview} />
	{/if}

	{#if inPrimaryContext}
		<ArgoApplicationConnection {inspection} {workspaceReadContext} />
	{:else}
		<p class="rounded-lg border bg-surface-1 p-3 text-xs text-muted-foreground">Uses the Kubernetes API of {clusterContext}. A connected Argo CD profile works only in the primary context, {workspace.clusterContext}.</p>
	{/if}

	{#if snapshot}
		<ArgoOperationProgress inspector={snapshot} />
		<ArgoRecordedOperation inspector={snapshot} {transport} {canOperate} retryBlocked={busy} terminateBlocked={Boolean(requesting)}
			onRetry={() => void executeOperation(operation("retry"))} onTerminate={() => void executeOperation(operation("terminate"))} />
	{/if}
	{#if operationMessage}
		<div class="flex items-center gap-2 rounded-lg border bg-surface-1 p-3 text-xs" role="status" aria-live="polite" aria-atomic="true">
			{#if trackedOperation?.busy || awaitingAnswer}<Spinner class="size-3.5" />{/if}<span>{operationMessage}</span>
		</div>
	{/if}
	{#if operationError}
		<Alert variant="destructive">
			<AlertTitle>
				{unconfirmed
					? "Operation unconfirmed"
					: observationPending
					? "Operation status unavailable"
					: operationBlocker === "permission"
						? "Permission blocker"
						: operationBlocker === "provider connection"
							? "Provider connection blocker"
							: "Operation support blocker"}
			</AlertTitle>
			<AlertDescription class="flex flex-wrap items-center justify-between gap-2"><span>{operationError}</span>{#if observationPending}<Button type="button" size="sm" variant="outline" onclick={() => void retryAcceptedRefresh()}>Retry state refresh</Button>{:else if lastOperationRequest}<Button type="button" size="sm" variant="outline" disabled={busy} onclick={retryOperation}>Retry operation</Button>{/if}</AlertDescription>
		</Alert>
	{/if}
	{#if trackedRecovery}<RecoveryPanel recovery={trackedRecovery} onCheck={() => void checkRecovery()} />{/if}
	{#if dataError}
		<FriendlyError
			error={dataError}
			context={{
				operation: "detailsLoad",
				fallbackTitle: transport === "connected" ? "Connected Argo CD snapshot unavailable" : "Kubernetes Application snapshot unavailable",
			}}
		/>
		<Button type="button" size="sm" variant="outline" onclick={() => void inspection.refresh()}>Retry snapshot</Button>
	{/if}

	{#each conditionRows as condition}
		<div class="flex items-start gap-2 rounded-lg border border-amber-500/25 bg-amber-500/5 p-3 text-xs">
			<TriangleAlert class="mt-0.5 size-3.5 shrink-0 text-amber-400" />
			<div class="min-w-0"><div class="font-medium">{condition.type}</div><div class="mt-0.5 break-words leading-relaxed text-muted-foreground">{condition.message}</div></div>
		</div>
	{/each}

	<ArgoReconciliationPane
		{client} {applicationRequest} {scopeKey} {clusterContext} {workspaceId} {kubeconfigEnvVar}
		{managedResources} {snapshot} request={inspection.current.request} sourceReady={workspaceReadContext.sourceReady}
		{connectionReady} {transport} {connectionId} {active} {loading} {dataError}
		actionsDisabled={!canOperate || busy} onResourceAction={reviewResourceAction}
	>
		{#snippet delivery()}
			<ArgoApplicationDelivery {matchingSummary} {applicationSpec} {configuredRevision}
				history={snapshot?.history ?? []} {application} {selectedHistoryKey} {selectedHistory} {selectHistory} />
		{/snippet}
	</ArgoReconciliationPane>

</div>

<Dialog open={confirmationOpen} onOpenChange={(open: boolean) => { if (!open) closeSyncConfirmation(); }}>
	<DialogContent>
		<DialogHeader><DialogTitle>Confirm advanced sync</DialogTitle><DialogDescription>These choices go beyond Application defaults. Type Application name to continue.</DialogDescription></DialogHeader>
		{#if pendingSync}
			<div class="grid grid-cols-[5rem_minmax(0,1fr)] gap-x-3 gap-y-1 rounded-md border bg-muted/20 p-3 text-xs">
				<span class="text-muted-foreground">Revision</span><span class="break-all">{pendingSync.revision || defaultRevision}</span>
				<span class="text-muted-foreground">Prune</span><span>{pendingSync.prune ? "Enabled" : "Disabled"}</span>
				<span class="text-muted-foreground">Dry run</span><span>{pendingSync.dryRun ? "Enabled" : "Disabled"}</span>
				<span class="text-muted-foreground">Replace</span><span>{pendingSync.replace ? "Enabled" : "Disabled"}</span>
			</div>
		{/if}
		<Field><FieldLabel>Type {resourceSummary.name} to confirm</FieldLabel><Input bind:value={confirmationName} /></Field>
		<div class="flex justify-end gap-2"><Button type="button" variant="outline" onclick={closeSyncConfirmation}>Cancel</Button><Button type="button" disabled={confirmationName !== resourceSummary.name || !pendingSync} onclick={confirmAdvancedSync}>Confirm sync</Button></div>
	</DialogContent>
</Dialog>

{#snippet SignalCard(value: number, label: string, description: string)}
	<div class="bg-surface-1 p-2.5"><div class="flex items-baseline gap-1.5"><div class="text-base font-semibold tabular-nums">{value}</div><div class="text-xs font-medium">{label}</div></div><div class="mt-0.5 text-eyebrow text-muted-foreground">{description}</div></div>
{/snippet}
