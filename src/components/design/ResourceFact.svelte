<script lang="ts">
	import type { StatusTone } from "@/components/status-badge-styles";

	let { label, tone = "neutral" }: { label: string; tone?: StatusTone } = $props();
</script>

<span data-tone={tone} title={label}>{label}</span>

<style>
	span {
		display: inline-block;
		align-self: center;
		max-width: 100%;
		padding: 2px var(--kc-inset);
		border-radius: var(--kc-radius);
		background: color-mix(in srgb, currentColor 7%, transparent);
		font-size: var(--kc-label);
		line-height: var(--kc-line);
		font-weight: 500;
		overflow-wrap: anywhere;
		font-variant-numeric: tabular-nums;
	}
	[data-tone="error"] { color: var(--kc-danger); }
	[data-tone="warning"] { color: var(--kc-warning); }
	[data-tone="info"] { color: var(--primary); }
</style>
