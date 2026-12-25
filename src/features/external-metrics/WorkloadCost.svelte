<script lang="ts">
	import type { AreaDetailProps } from "@/lib/area-props";
	import { formatCpuMillicores, formatMemoryBytes } from "@/lib/resource-metrics";
	import CostReport from "./CostReport.svelte";

	let { client, context, kubeconfigEnvVar, target, active }: AreaDetailProps = $props();

	const live = $derived(target.metrics);
</script>

<CostReport
	{client}
	{context}
	{kubeconfigEnvVar}
	{active}
	title="Workload cost"
	namespaces={target.namespace ? [target.namespace] : []}
	workload={target}
	withoutProvider={live && `Live usage now: CPU ${formatCpuMillicores(live.cpuMillicores)}, memory ${formatMemoryBytes(live.memoryBytes)}.`}
/>
