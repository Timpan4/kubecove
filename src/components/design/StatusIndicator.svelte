<script lang="ts">
	import type { HealthAssessmentState } from "@/lib/types";
	let { state, label }: { state: HealthAssessmentState | "pending"; label: string } = $props();
</script>

<span class="indicator" data-state={state}>{label}</span>

<style>
	.indicator {
		--tone: var(--kc-quiet);
		display: inline-flex;
		flex: none;
		align-items: center;
		gap: var(--kc-gap);
		padding-block: 2px;
		color: var(--tone);
		font-size: var(--kc-label);
		line-height: var(--kc-line);
		font-weight: 500;
		white-space: nowrap;
	}
	.indicator:not([data-state="pending"])::before {
		content: "";
		width: var(--kc-dot);
		height: var(--kc-dot);
		border-radius: 50%;
		background: var(--tone);
	}
	[data-state="healthy"] { --tone: var(--kc-success); color: var(--foreground); }
	[data-state="needsAttention"] { --tone: var(--kc-warning); }
	[data-state="degraded"] { --tone: var(--kc-danger); }
	[data-state="needsAttention"], [data-state="degraded"] {
		border-radius: var(--kc-radius);
		background: color-mix(in srgb, var(--tone) 9%, transparent);
		padding-inline: var(--kc-inset);
	}
</style>
