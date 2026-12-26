<script lang="ts">
	import StatusIndicator from "@/components/design/StatusIndicator.svelte";
	import PartialEvidence from "@/components/design/PartialEvidence.svelte";
	import RestartCount from "@/components/design/RestartCount.svelte";

	const rows = [
		["needsAttention", "Needs attention", "payments-api-7d9c9b7f8d-k2r9p"],
		["healthy", "Healthy", "payments-api-7d9c9b7f8d-x4m8v"],
		["degraded", "Degraded", "payments-ingress"],
		["unknown", "Unknown", "payments-secret"],
		["notEvaluated", "Not evaluated", "payments-config"],
		["pending", "Loading", "payments-worker"],
	] as const;
</script>

<section>
	<h1>Resource health</h1>
	{#each rows as [state, label, name] (name)}
		<div>
			<span>{name}</span>
			<StatusIndicator {state} {label} />
			{#if state === "needsAttention"}
				<PartialEvidence />
				<RestartCount count={2} />
			{/if}
		</div>
	{/each}
</section>

<style>
	section { display: grid; padding: 32px; gap: 16px; font-size: var(--kc-body); line-height: var(--kc-body-line); }
	div { display: flex; align-items: center; gap: 6px; }
	div > span:first-child { width: 260px; }
</style>
