<script lang="ts">
	import { Badge } from "@/components/ui/svelte";
	import { STATUS_BADGE_STYLES, type StatusTone } from "@/components/status-badge-styles";

	let { tone, label }: { tone: StatusTone; label: string } = $props();
	const style = $derived(STATUS_BADGE_STYLES[tone]);
</script>

<Badge variant={style.variant} class={style.className}>{label}</Badge>
