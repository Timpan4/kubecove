<script module lang="ts">
	const loadCapacity = () => import("@/features/access-capacity/CapacityChain.svelte");
	const loadMetrics = () => import("@/features/external-metrics/MetricHistory.svelte");
	const loadCost = () => import("@/features/external-metrics/WorkloadCost.svelte");
	const loadDebug = () => import("@/features/debug-containers/DebugContainerSection.svelte");
	const loadFiles = () => import("@/features/container-files/ContainerFiles.svelte");
	const WORKLOADS = [
		{ id: "capacity", load: loadCapacity, label: "capacity" },
		{ id: "metricHistory", load: loadMetrics, label: "metric history" },
		{ id: "workloadCost", load: loadCost, label: "workload cost" },
	];
	const POD = [...WORKLOADS, { id: "debugContainers", load: loadDebug, label: "debug containers" }, { id: "containerFiles", load: loadFiles, label: "container files" }];
	const API_VERSIONS = new Map([
		["Pod", "v1"], ["Deployment", "apps/v1"], ["ReplicaSet", "apps/v1"], ["StatefulSet", "apps/v1"], ["DaemonSet", "apps/v1"],
		["Job", "batch/v1"], ["CronJob", "batch/v1"],
	]);
</script>

<script lang="ts">
	import DeferredSurface from "@/components/DeferredSurface.svelte";
	import type { AreaDetailProps, OpenResource } from "@/lib/area-props";
	import type { TauriClient } from "@/lib/tauri";
	import type { ResourceSummary } from "@/lib/types";

	let { client, resource, detailResource, kubeconfigSourceKey, replaced, hasEphemeralContainers, active, onOpenResource }: {
		client: TauriClient;
		resource: ResourceSummary;
		detailResource: ResourceSummary;
		kubeconfigSourceKey?: string;
		replaced: boolean;
		hasEphemeralContainers: boolean;
		active: boolean;
		onOpenResource: OpenResource;
	} = $props();

	// A custom kind can share a built-in name.
	const builtIn = $derived(!resource.dynamic && API_VERSIONS.get(resource.kind) === (resource.apiVersion ?? API_VERSIONS.get(resource.kind)));
	const sections = $derived(!builtIn || !API_VERSIONS.has(resource.kind) ? [] : resource.kind === "Pod" ? POD : WORKLOADS);
	const uid = $derived(resource.uid ?? detailResource.uid);
	const sectionProps = $derived<AreaDetailProps>({
		client,
		context: resource.cluster,
		kubeconfigEnvVar: kubeconfigSourceKey,
		target: replaced ? resource : { ...detailResource, uid },
		replaced,
		hasEphemeralContainers,
		active,
		onOpenResource,
	});
</script>

{#key JSON.stringify([resource.cluster, resource.kind, resource.namespace, resource.name, uid, kubeconfigSourceKey])}
	{#each sections as { id, load, label } (id)}
		<!-- The section inside is the landmark, and no link moves the focus here, so the wrapper has no role. -->
		<div data-details-section={id} class="flex flex-col gap-3 *:mb-0 empty:hidden">
			<DeferredSurface {load} {label} showPending={false}>
				{#snippet children(Section)}<Section {...sectionProps} />{/snippet}
			</DeferredSurface>
		</div>
	{/each}
{/key}
