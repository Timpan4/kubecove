<script lang="ts">
	import { Spinner } from "@/components/ui/svelte";
	let { label, compact = false }: { label: string; compact?: boolean } = $props();
</script>

<div role="status" class:compact class="flex items-center justify-center gap-2 text-sm text-muted-foreground">
	<Spinner class="size-4" />
	<span>{label}</span>
</div>

<style>
	div { min-height: var(--kc-loading-height); }
	.compact { min-height: var(--kc-empty-height); font-size: 0.75rem; }
</style>
