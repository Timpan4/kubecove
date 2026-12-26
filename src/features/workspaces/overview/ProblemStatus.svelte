<script lang="ts">
	import StatusLabel from "@/components/design/StatusLabel.svelte";
	import type { ResourceSummary } from "@/lib/types";
	import type { ProblemTone } from "./model";
	import { TONE_LABEL } from "./view";

	let { resource, tone }: { resource: ResourceSummary; tone: ProblemTone } = $props();
</script>

<StatusLabel tone={tone === "degraded" ? "error" : "warning"} label={resource.status ?? TONE_LABEL[tone]} />
{#if resource.healthAssessment?.reasons[0]}
	<p class="mt-1 text-muted-foreground">{resource.healthAssessment.reasons[0]}</p>
{/if}
