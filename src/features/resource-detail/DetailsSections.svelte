<script lang="ts">
	import { useQueryClient } from "@tanstack/svelte-query";
	import type { Snippet } from "svelte";
	import { rememberRecoveryOrigin } from "@/features/gitops/recovery/recovery-origin";
	import { hasRollout, type ObservedRead, RolloutDiagnosis } from "@/features/rollout-diagnosis";
	import type { DeliveryTrace as Trace, DeliveryTraceTarget } from "@/lib/delivery-types";
	import { type GatewayInspection as Gateway, isGatewayResource } from "@/lib/gateway-inspection";
	import type { LogTarget, PathStateDetailTab } from "@/lib/path-state";
	import type { ProfileTarget, ResourceProfile as Profile } from "@/lib/profile-types";
	import { queryKeys } from "@/lib/queryKeys";
	import type { FluxAutomationTrace } from "@/lib/flux-automation-types";
	import { hasStorageDiagnosis, type StorageDiagnosis as Storage } from "@/lib/storage-diagnosis";
	import type { TauriClient } from "@/lib/tauri";
	import type { RequestPath as Path, ResourceDetailsFull, ResourceSummary } from "@/lib/types";
	import type { WorkloadDiagnosis as Diagnosis } from "@/lib/workload-diagnosis-types";
	import type { WorkspaceReadContext } from "@/lib/workspaceReadContext";
	import AreaSections from "./AreaSections.svelte";
	import DeliveryTrace from "./DeliveryTrace.svelte";
	import { type DetailsEvidence, rolloutStates, SECTION_TITLES, type SectionId, sectionOrder, sectionStating, unexplainedSignals } from "./details-composition";
	import { cachedReads } from "./details-reads.svelte";
	import FluxAutomationSection from "./FluxAutomationSection.svelte";
	import { fluxAutomationTarget } from "./flux-automation";
	import GatewayInspection from "./GatewayInspection.svelte";
	import type { IncidentSignal } from "./helpers";
	import { imagePullEvidence } from "./pod-image-pull-evidence";
	import PodImagePullEvidence from "./PodImagePullEvidence.svelte";
	import RequestPath from "./RequestPath.svelte";
	import { canFollowRequest } from "./request-path-model";
	import ResourceProfile from "./ResourceProfile.svelte";
	import SectionLink from "./SectionLink.svelte";
	import type { ConsumersTarget } from "./source-consumers";
	import { showSection } from "./show-section";
	import SourceConsumers from "./SourceConsumers.svelte";
	import StorageDiagnosis from "./StorageDiagnosis.svelte";
	import WorkloadDiagnosis from "./WorkloadDiagnosis.svelte";
	import { diagnosisApplies } from "./workload-diagnosis";

	let {
		client, resource, detailResource, details, resourceKey, liveUid, replaced, deliveryTarget, profileTarget, consumersTarget, workspace,
		active, signals, incident, formatFullTimestamp, onResourceInspect, onObservedChange,
	}: {
		client: TauriClient;
		/** The opened row. `detailResource` is the same object as the details read returned it. */
		resource: ResourceSummary;
		detailResource: ResourceSummary;
		/** Undefined until the details read returns. Delivery and Rollout do not wait for it. */
		details: ResourceDetailsFull | undefined;
		resourceKey: string;
		liveUid: string | undefined;
		replaced: boolean;
		deliveryTarget: DeliveryTraceTarget | null;
		profileTarget: ProfileTarget | null;
		consumersTarget: ConsumersTarget | null;
		workspace: WorkspaceReadContext;
		/** Whether the Details tab is open. */
		active: boolean;
		signals: IncidentSignal[];
		/** The incident summary: its signals, and whether the sections above it state all active ones. */
		incident: Snippet<[IncidentSignal[], boolean]>;
		formatFullTimestamp: (timestamp: string | null | undefined) => string;
		onResourceInspect: (resource: ResourceSummary, tab?: PathStateDetailTab, logs?: LogTarget) => void;
		/** A rollout read found a change. */
		onObservedChange: () => void;
	} = $props();

	const cache = useQueryClient();
	function inspectDelivery(target: ResourceSummary, tab?: PathStateDetailTab, logs?: LogTarget) {
		// A retry started from the controller is judged by the workload the user came from.
		rememberRecoveryOrigin(target, detailResource);
		onResourceInspect(target, tab, logs);
	}
	const sourceReady = $derived(workspace.sourceReady);
	const kubeconfigSourceKey = $derived(workspace.kubeconfigSourceKey);
	const uid = $derived(liveUid ?? detailResource.uid ?? undefined);
	const diagnosisUid = $derived(detailResource.uid ?? liveUid);
	const storageApplies = $derived(details !== undefined && hasStorageDiagnosis(detailResource));
	const automationTarget = $derived(fluxAutomationTarget(detailResource, resource.uid ?? detailResource.uid ?? liveUid));
	const diagnosed = $derived(diagnosisApplies(detailResource, details?.status, Boolean(details?.metadata?.deletionTimestamp)));

	const hasEphemeralContainers = $derived.by(() => {
		const statuses = details?.status?.ephemeralContainerStatuses;
		return Array.isArray(statuses) && statuses.length > 0;
	});

	const read = cachedReads<SectionId>(cache, () => ({
		...(storageApplies && { storage: queryKeys.storageDiagnosis(detailResource, kubeconfigSourceKey, uid, detailResource.status) }),
		...(diagnosed && { diagnosis: queryKeys.workloadDiagnosis(detailResource, kubeconfigSourceKey, diagnosisUid) }),
		...(hasRollout(resource) && { rollout: queryKeys.rolloutDiagnosis(resource, kubeconfigSourceKey) }),
		...(canFollowRequest(resource) && { requestPath: queryKeys.requestPath(resource, kubeconfigSourceKey) }),
		...(isGatewayResource(resource) && { gateway: queryKeys.gatewayInspection(resource, kubeconfigSourceKey) }),
		...(automationTarget && { automation: queryKeys.fluxAutomation(detailResource.cluster, automationTarget, kubeconfigSourceKey) }),
		...(deliveryTarget && { delivery: queryKeys.deliveryTrace(resource, kubeconfigSourceKey, deliveryTarget.uid) }),
		...(profileTarget && { profile: queryKeys.resourceProfile(resource, kubeconfigSourceKey, profileTarget.uid, profileTarget.disabled) }),
	}));
	const evidence: DetailsEvidence = $derived({
		uid: diagnosisUid,
		storage: read<Storage>("storage"),
		imagePull: detailResource.dynamic || detailResource.apiVersion !== "v1" ? [] : imagePullEvidence(details?.status, detailResource.kind),
		diagnosis: read<Diagnosis>("diagnosis"),
		rollout: read<ObservedRead>("rollout")?.diagnosis,
		requestPath: read<Path>("requestPath"),
		gateway: read<Gateway>("gateway"),
		automation: read<FluxAutomationTrace>("automation"),
		delivery: read<Trace>("delivery"),
		// The profile stays on the opened object, and the signals describe the one that has its name now.
		profile: replaced ? undefined : read<Profile | null>("profile"),
	});
	const order = $derived(sectionOrder(evidence));
	const unexplained = $derived(unexplainedSignals(evidence, signals));

	let root: HTMLDivElement;
	const show = (id: SectionId) => showSection(root, id);
</script>

{#snippet quote(message: string)}
	{@const stating = sectionStating(evidence, message)}
	{#if stating}
		<SectionLink text="Same message as in" title={SECTION_TITLES[stating]} onShow={() => show(stating)} />
	{:else}
		<p class="break-words">{message}</p>
	{/if}
{/snippet}

{#snippet rolloutCause()}
	<SectionLink text="The cause is in" title={SECTION_TITLES.rollout} onShow={() => show("rollout")} />
{/snippet}

<!-- Keyed, so a section that moves up keeps its read, its open evidence and its focus. -->
<div bind:this={root} class="contents">
	{#each order as id (id)}
		<!-- A link moves the focus here, so the wrapper needs a name and a visible outline. The section inside it is the landmark. -->
		<div data-details-section={id} role="group" aria-label={id === "incident" ? "Incident summary" : SECTION_TITLES[id]} tabindex="-1"
			class="flex flex-col gap-3 rounded-md focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring *:mb-0 empty:hidden">
			{#if id === "incident"}
				{#if details}{@render incident(unexplained.slice(0, 3), unexplained.length < signals.length)}{/if}
			{:else if id === "imagePull"}
				<PodImagePullEvidence evidence={evidence.imagePull} />
			{:else if !sourceReady}
				<!-- The reads need the workspace's credentials. -->
			{:else if id === "delivery"}
				{#if active && deliveryTarget}
					<DeliveryTrace {client} {resource} target={deliveryTarget} {kubeconfigSourceKey} {replaced} onInspect={inspectDelivery}
						statedElsewhere={(blocker) => rolloutStates(evidence, blocker)} cause={rolloutCause} />
				{/if}
			{:else if id === "rollout"}
				{#if active && hasRollout(resource)}
					<RolloutDiagnosis {client} {resource} {kubeconfigSourceKey} onInspect={onResourceInspect} {quote} record {onObservedChange} />
				{/if}
			{:else if id === "profile"}
				{#if active && profileTarget}
					<ResourceProfile {client} {resource} target={profileTarget} {kubeconfigSourceKey} onInspect={onResourceInspect} />
				{/if}
			{:else if id === "consumers"}
				{#if active && consumersTarget}
					<SourceConsumers {client} {resource} target={consumersTarget} {workspace} onInspect={onResourceInspect} />
				{/if}
			{:else if !details}
				<!-- The rest describe the object that the details read returns. -->
			{:else if id === "storage"}
				{#if storageApplies}
					{#key JSON.stringify([resourceKey, uid, kubeconfigSourceKey])}
						<StorageDiagnosis {client} resource={detailResource} {uid} {kubeconfigSourceKey} {formatFullTimestamp} {onResourceInspect} />
					{/key}
				{/if}
			{:else if id === "gateway"}
				{#if active && isGatewayResource(resource)}
					<GatewayInspection {client} {resource} uid={detailResource.uid} resourceVersion={String(details.metadata?.resourceVersion ?? "")}
						{kubeconfigSourceKey} {formatFullTimestamp} onInspect={onResourceInspect} />
				{/if}
			{:else if id === "automation"}
				{#if automationTarget}
					<FluxAutomationSection {client} cluster={detailResource.cluster} target={automationTarget} {kubeconfigSourceKey} {formatFullTimestamp} />
				{/if}
			{:else if id === "requestPath"}
				{#if canFollowRequest(resource)}
					<RequestPath {client} {resource} {kubeconfigSourceKey} {active} {formatFullTimestamp} onOpenResource={onResourceInspect} />
				{/if}
			{:else if active && diagnosed}
				<WorkloadDiagnosis {client} resource={detailResource} uid={diagnosisUid} {kubeconfigSourceKey} formatTime={formatFullTimestamp}
					onInspect={(target, logs) => onResourceInspect(target, logs && "logs", logs)} />
			{/if}
		</div>
	{/each}
	{#if details && sourceReady}
		<AreaSections {client} {resource} {detailResource} {kubeconfigSourceKey} {replaced} {hasEphemeralContainers} {active} onOpenResource={onResourceInspect} />
	{/if}
</div>
