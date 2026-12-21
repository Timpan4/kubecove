<script lang="ts">
	import { useViewport } from "@xyflow/svelte";

	import type { FlowTopologyNode } from "./topology";
	import { CANVAS_PADDING } from "./topology-layout";

	const { grid, nodes, viewportHeight }: { grid: boolean; nodes: FlowTopologyNode[]; viewportHeight: number } = $props();
	const viewport = useViewport();
	// Drop intermediate points at low zoom while retaining the same graph origin.
	const step = $derived.by(() => {
		let gap = 32 * viewport.current.zoom;
		while (gap > 0 && gap < 22) gap *= 2;
		return gap || 32;
	});
	const dividers = $derived.by(() => {
		const tops = new Set<number>();
		let firstRow = Infinity;
		const stops: { x: number; y: number; top: number }[] = [];
		let right = CANVAS_PADDING;
		for (const node of nodes) {
			if (!node.parentId) firstRow = Math.min(firstRow, node.position.y);
			if (node.parentId || node.type !== "ownershipResource") continue;
			if (node.data.referenceStop) {
				stops.push({ x: node.position.x, y: node.position.y + (node.height ?? 0) / 2, top: node.position.y });
			}
			if (node.data.branchStart) tops.add(node.position.y);
			right = Math.max(right, node.position.x + (node.width ?? 0));
		}
		// A section header may already have replaced the first branch divider.
		tops.delete(firstRow);
		return {
			stops: stops.sort((a, b) => a.y - b.y),
			rows: [...tops].sort((a, b) => a - b),
			width: right - CANVAS_PADDING + 20,
		};
	});
	const visible = $derived.by(() => {
		const { y, zoom } = viewport.current;
		const { rows } = dividers;
		let lo = 0, hi = rows.length;
		while (lo < hi) {
			const mid = (lo + hi) >>> 1;
			if ((rows[mid] - 23) * zoom + y < 0) lo = mid + 1;
			else hi = mid;
		}
		const positions: number[] = [];
		for (let i = lo; i < rows.length; i++) {
			const top = (rows[i] - 23) * zoom + y;
			if (top > viewportHeight) break;
			positions.push(top);
		}
		return positions;
	});
	// Keep the reference line separate from the ownership edges and arrow counts.
	const references = $derived.by(() => {
		const { stops } = dividers;
		if (stops.length < 2) return;
		const { x, y, zoom } = viewport.current;
		const gutter = x + (CANVAS_PADDING - 30) * zoom;
		const point = (stop: typeof stops[number]) => ({ x: x + stop.x * zoom, y: y + stop.y * zoom });
		const first = point(stops[0]);
		const last = stops[stops.length - 1];
		const end = point(last);
		const startY = Math.max(first.y, -32);
		const endY = Math.min(end.y, viewportHeight + 32);
		if (endY <= startY) return;
		const bend = Math.min(12 * zoom, (endY - startY) / 2);
		const later = last.x > CANVAS_PADDING;
		const turn = later ? Math.min(y + (last.top - 15) * zoom, viewportHeight + 32) : endY;
		let d = `M${first.x} ${startY} H${gutter + bend} Q${gutter} ${startY} ${gutter} ${startY + bend}
			V${turn - bend} Q${gutter} ${turn} ${gutter + bend} ${turn}`;
		if (later) d += ` H${end.x - 9 * zoom} V${endY}`;
		d += ` H${end.x}`;
		const dots = [first, end];
		for (let i = 1; i < stops.length - 1; i++) {
			const p = point(stops[i]);
			if (p.y < -4) continue;
			if (p.y > viewportHeight + 4) break;
			d += ` M${p.x} ${p.y} H${gutter}`;
			dots.push(p);
		}
		return { d, dots, zoom };
	});
</script>

{#if grid}
<div aria-hidden="true" class="map-grid"
	style:background-size={step + "px " + step + "px"}
	style:transform={`translate3d(${viewport.current.x % step - 1.5 * step}px, ${viewport.current.y % step - 1.5 * step}px, 0)`}
></div>
{/if}
{#each visible as top}
	<div class="pointer-events-none absolute h-px bg-muted-foreground/30" aria-hidden="true"
		style:top={Math.round(top) + "px"}
		style:left={(CANVAS_PADDING - 10) * viewport.current.zoom + viewport.current.x + "px"}
		style:width={dividers.width * viewport.current.zoom + "px"}></div>
{/each}

{#if references}
	<svg data-map-references aria-hidden="true" class="pointer-events-none absolute inset-0 size-full text-violet-300">
		<path style:--reference-flow-distance={4 * Math.max(3, 8 * references.zoom)} d={references.d} fill="none" stroke="currentColor" stroke-linecap="round"
			stroke-width={Math.max(1.5, 3 * references.zoom)} stroke-dasharray={Math.max(3, 8 * references.zoom)} />
		{#each references.dots as dot}
			<circle cx={dot.x} cy={dot.y} r={Math.max(2, 4 * references.zoom)} fill="currentColor" />
		{/each}
	</svg>
{/if}

<style>
	.map-grid {
		position: absolute;
		inset: 0 -120px -120px 0;
		pointer-events: none;
		background-image: radial-gradient(circle, var(--muted-foreground) 0.8px, transparent 1.25px);
		opacity: 0.34;
	}
</style>
