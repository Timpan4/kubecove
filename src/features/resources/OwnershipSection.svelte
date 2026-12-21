<script lang="ts">
	import { ChevronDown, ChevronRight } from "lucide-svelte";
	import type { NodeProps } from "@xyflow/svelte";
	import type { FlowTopologyNode } from "./topology";

	let { data }: NodeProps<FlowTopologyNode> = $props();
	const Toggle = $derived(data.expanded ? ChevronDown : ChevronRight);
</script>

<button type="button" aria-expanded={data.expanded} aria-label={data.label + " section, " + data.count} class="flex size-full cursor-pointer items-center gap-3 text-[19px] font-semibold text-foreground hover:text-primary">
	<Toggle class="size-5 shrink-0" aria-hidden="true" />
	<span class="truncate">{data.label}</span>
	<span class="text-[17px] font-medium tabular-nums text-muted-foreground">{data.count}</span>
	<span class="h-px flex-1 bg-muted-foreground/35"></span>
</button>
