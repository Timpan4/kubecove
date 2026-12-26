<script lang="ts">
	let { count }: { count: number } = $props();
</script>

<span class:critical={count > 5}>{count}</span>

<style>
	span {
		color: var(--kc-warning);
		font-size: var(--kc-body);
		line-height: var(--kc-body-line);
		font-weight: 500;
		font-variant-numeric: tabular-nums;
	}
	.critical { color: var(--kc-danger); }
</style>
