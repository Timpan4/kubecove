<script lang="ts">
	import type { HelmChartDetails } from "@/lib/helm-operations-types";
	import OperationSection from "./OperationSection.svelte";

	let { details }: { details: HelmChartDetails } = $props();

	const missing = $derived(details.dependencies.filter((dependency) => dependency.missing).map(({ name }) => name));
	const facts = $derived([
		details.chart.appVersion && `App version ${details.chart.appVersion}`,
		details.kubeVersion && `Kubernetes ${details.kubeVersion}`,
		details.hasSchema ? "Values are checked against its schema" : "No values schema",
		details.crds.length && "Contains CRDs",
		details.usesLookup && "Templates read the cluster",
	].filter(Boolean).join(". "));
</script>

<OperationSection title="Selected chart">
	<p class="wrap-anywhere text-sm font-medium">{details.chart.name} {details.chart.version}</p>
	<p class="mt-1 break-all font-mono">sha256:{details.digest}</p>
	<p class="mt-1 wrap-anywhere text-muted-foreground">From {details.origin}. {details.digestVerified ? "The digest matches the source." : "No source confirmed this digest."}</p>
	<p class="mt-1 wrap-anywhere text-muted-foreground">{facts}.</p>
	{#if details.description}<p class="mt-1 wrap-anywhere text-muted-foreground">{details.description}</p>{/if}
	{#if details.deprecated}<p class="mt-1">This chart is deprecated.</p>{/if}
	{#if missing.length}<p class="mt-1 wrap-anywhere">Not packaged with this chart: {missing.join(", ")}. KubeCove does not download dependencies.</p>{/if}
	{#if details.defaultValuesYaml}
		<details class="mt-2">
			<summary class="cursor-pointer rounded-sm font-medium focus-visible:outline-2 focus-visible:outline-ring">Default values</summary>
			<!-- svelte-ignore a11y_no_noninteractive_tabindex -- Long text scrolls, so the keyboard has to reach it. -->
			<pre tabindex="0" aria-label="Default values text" class="mt-1 max-h-60 overflow-auto rounded-md border bg-muted/15 p-3 font-mono leading-5">{details.defaultValuesYaml}</pre>
		</details>
	{/if}
</OperationSection>
