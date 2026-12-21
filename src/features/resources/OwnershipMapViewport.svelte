<script lang="ts">
	import { tick } from "svelte";
	import { prefersReducedMotion } from "svelte/motion";
	import { useSvelteFlow } from "@xyflow/svelte";
	import {
		type FlowTopologyEdge,
		type FlowTopologyNode,
	} from "./topology";

	import { flowTopologyFitForViewport, prepareFlowTopologyFit } from "./topology-implementation";

	const FIT_VIEW_DURATION_MS = 260;
	const SELECTED_FIT_VIEW_DURATION_MS = 120;

	let {
		nodes,
		edges,
		selectedNodeId,
		viewportWidth,
		viewportHeight,
		viewportKey,
		groupRevision,
	}: {
		nodes: FlowTopologyNode[];
		edges: FlowTopologyEdge[];
		selectedNodeId: string | null;
		viewportWidth: number;
		viewportHeight: number;
		viewportKey: string;
		groupRevision: number;
	} = $props();

	const flow = useSvelteFlow<FlowTopologyNode, FlowTopologyEdge>();
	let lastFitKey = "";
	let lastGroupRevision: number | undefined;
	const fit = $derived(prepareFlowTopologyFit(nodes, edges, selectedNodeId));
	const fitPlan = $derived(
		flowTopologyFitForViewport(fit, viewportKey, {
			width: viewportWidth,
			height: viewportHeight,
		}),
	);
	const fitDuration = $derived(
		fitPlan?.focused ? SELECTED_FIT_VIEW_DURATION_MS : FIT_VIEW_DURATION_MS,
	);
	const viewportDuration = $derived(prefersReducedMotion.current ? 0 : fitDuration);

	$effect(() => {
		const plan = fitPlan;
		// Treat the new bounds as already fitted on a toggle. A later watch
		// refresh with the same geometry must not undo the user's pan or zoom.
		const toggled = lastGroupRevision !== undefined && lastGroupRevision !== groupRevision;
		lastGroupRevision = groupRevision;
		if (toggled && plan) lastFitKey = plan.key;
		if (
			!plan ||
			plan.key === lastFitKey ||
			globalThis.window === undefined
		) return;
		let secondFrame: number | null = null;
		const firstFrame = window.requestAnimationFrame(() => {
			secondFrame = window.requestAnimationFrame(() => {
				// A plan counts as fitted only here. A graph update with the same key
				// reruns this effect and cancels the frames, and must schedule them again.
				lastFitKey = plan.key;
				void tick().then(() =>
					flow.setViewport(plan.viewport, { duration: viewportDuration }),
				);
			});
		});
		return () => {
			window.cancelAnimationFrame(firstFrame);
			if (secondFrame !== null) window.cancelAnimationFrame(secondFrame);
		};
	});
</script>
