import assert from "node:assert/strict";
import { describe } from "vitest";
import {
	applyFlowTopologySelectionWithIndex,
	buildFlowTopology,
	buildFlowTopologyFitPlan,
	buildFlowTopologyLayout,
	buildFlowTopologySelectionIndex,
	getFlowTopologyBounds,
	flowTopologyFitForViewport,
	prepareFlowTopologyFit,
	topologyTranslateExtentFromBounds,
} from "@/features/resources/topology-implementation";
import {
	buildFlowTopologyLayoutState,
	buildFlowTopologyView,
	buildFlowTopologyViewFromLayoutState,
} from "@/features/resources/topology-view";
import type { FlowTopologyNode } from "@/features/resources/topology-types";
import { benchmark } from "./benchmark";
import {
	buildBranchingTopology,
	buildOwnershipTopology,
} from "./topology-benchmark-fixtures";

const topology = buildOwnershipTopology(500);
assert.equal(topology.nodes.length, 1_000);
assert.equal(topology.nodes[0]?.kind, "Deployment");
assert.equal(topology.nodes[0]?.name, "api-0");
assert.equal(topology.nodes[1]?.kind, "Pod");
assert.equal(topology.nodes[1]?.name, "api-0-pod");
const selectedIds = topology.nodes
	.filter((node) => node.kind === "Pod")
	.slice(0, 50)
	.map((node) => node.id);
const layout = buildFlowTopologyLayout(topology, null);
const selectionIndex = buildFlowTopologySelectionIndex(topology);
const expandedStandaloneKinds = new Set<string>();
const layoutState = buildFlowTopologyLayoutState(
	topology,
	"ownership",
	expandedStandaloneKinds,
	null,
);
const selectionTopology = buildBranchingTopology(1);
const rootSelectionNode = selectionTopology.nodes.find(
	(node) => node.kind === "CronJob",
);
const intermediateSelectionNode = selectionTopology.nodes.find(
	(node) => node.kind === "Job",
);
const sharedSelectionNode = selectionTopology.nodes.find(
	(node) =>
		node.kind === "Pod" &&
		selectionTopology.edges.filter((edge) => edge.target === node.id).length > 1,
);
const isolatedSelectionNode = selectionTopology.nodes.find(
	(node) => node.kind === "ConfigMap",
);
if (
	!rootSelectionNode ||
	!intermediateSelectionNode ||
	!sharedSelectionNode ||
	!isolatedSelectionNode
)
	throw new Error("Missing retained selection fixture nodes");
const selectionLayoutState = buildFlowTopologyLayoutState(
	selectionTopology,
	"networkFlow",
	new Set(),
	null,
);
const viewports = [
	{ width: 1280, height: 800 },
	{ width: 1440, height: 900 },
] as const;
const selectionCases = [
	{ label: "root", selectedNodeId: rootSelectionNode.id },
	{ label: "intermediate", selectedNodeId: intermediateSelectionNode.id },
	{ label: "shared", selectedNodeId: sharedSelectionNode.id },
	{ label: "isolated", selectedNodeId: isolatedSelectionNode.id },
	{ label: "missing", selectedNodeId: "missing-topology-node" },
];
const selectionLayoutPositions = new Map(
	selectionLayoutState.layout.nodes.map((node) => [node.id, node.position]),
);
const selectionCaseViews = selectionCases.map(({ selectedNodeId }) =>
	buildFlowTopologyViewFromLayoutState(selectionLayoutState, {
		mode: "networkFlow",
		selectedNodeId,
		showFullTopologyOnSelection: false,
		expandedStandaloneKinds,
		viewportSize: viewports[0],
	}),
);
const selectedView = buildFlowTopologyViewFromLayoutState(layoutState, {
	mode: "ownership",
	selectedNodeId: selectedIds[0] ?? null,
	showFullTopologyOnSelection: false,
	expandedStandaloneKinds,
	viewportSize: viewports[0],
});
const selectedFitPlan = buildFlowTopologyFitPlan(
	selectedView.graph.nodes,
	selectedView.graph.edges,
	selectedIds[0] ?? null,
	"ownership:1280x800",
	viewports[0],
);
const fullView = buildFlowTopologyViewFromLayoutState(layoutState, {
	mode: "ownership",
	selectedNodeId: null,
	showFullTopologyOnSelection: true,
	expandedStandaloneKinds,
	viewportSize: viewports[0],
});
const fullBounds = getFlowTopologyBounds(fullView.graph.nodes);
const fullFitPlan = buildFlowTopologyFitPlan(
	fullView.graph.nodes,
	fullView.graph.edges,
	null,
	"ownership:1280x800",
	viewports[0],
);
const resizedFitPlan = buildFlowTopologyFitPlan(
	fullView.graph.nodes,
	fullView.graph.edges,
	null,
	"ownership:1440x900",
	viewports[1],
);
const measuredNodes = fullView.graph.nodes.map((node) => ({
	...node,
	width: 220,
	height: 88,
	measured: { width: 220, height: 88 },
}));
const unmeasuredNodes = fullView.graph.nodes.map((node) => ({
	...node,
	width: undefined,
	height: undefined,
	measured: undefined,
}));
const missingParentNodes = fullView.graph.nodes.map((node, index) =>
	index === 0 ? { ...node, parentId: "missing-parent" } : node,
);
const measuredBounds = getFlowTopologyBounds(measuredNodes);
const unmeasuredBounds = getFlowTopologyBounds(unmeasuredNodes);
const missingParentBounds = getFlowTopologyBounds(missingParentNodes);
const measuredFitPlan = buildFlowTopologyFitPlan(
	measuredNodes,
	fullView.graph.edges,
	null,
	"ownership:measured",
	viewports[0],
);
const unmeasuredFitPlan = buildFlowTopologyFitPlan(
	unmeasuredNodes,
	fullView.graph.edges,
	null,
	"ownership:unmeasured",
	viewports[0],
);
const missingParentFitPlan = buildFlowTopologyFitPlan(
	missingParentNodes,
	fullView.graph.edges,
	null,
	"ownership:missing-parent",
	viewports[0],
);

assert.equal(selectedIds.length, 50);
assert.equal(fullView.graph.nodes.length, layoutState.layout.nodes.length);
assert(selectedView.graph.nodes.some((node) => node.data.selected));
assert(selectedFitPlan?.focused);
assert(fullFitPlan && !fullFitPlan.focused);
assert(fullView.graph.nodes.every((node) => !node.data.selected));
assert(resizedFitPlan && resizedFitPlan.key !== fullFitPlan.key);
assert(selectedFitPlan.key !== fullFitPlan.key);
assert(fullBounds && fullBounds.width > 0 && fullBounds.height > 0);
assert(measuredBounds && measuredBounds.width > 0 && measuredBounds.height > 0);
assert(unmeasuredBounds && unmeasuredBounds.width > 0 && unmeasuredBounds.height > 0);
assert(missingParentBounds && missingParentBounds.width > 0 && missingParentBounds.height > 0);
assert(measuredFitPlan && Number.isFinite(measuredFitPlan.viewport.zoom));
assert(unmeasuredFitPlan && Number.isFinite(unmeasuredFitPlan.viewport.zoom));
assert(missingParentFitPlan && Number.isFinite(missingParentFitPlan.viewport.zoom));
assert.equal(buildFlowTopologyFitPlan([], [], null, "empty", viewports[0]), null);
assert.equal(
	buildFlowTopologyFitPlan(
		fullView.graph.nodes,
		fullView.graph.edges,
		null,
		"zero-size",
		{ width: 0, height: 0 },
	),
	null,
);
assert(
	selectionCaseViews.slice(0, 4).every((view, index) =>
		view.graph.nodes.some(
			(node) => node.data.selected && node.id === selectionCases[index]?.selectedNodeId,
		),
	),
);
assert.equal(
	selectionCaseViews[4]?.graph.nodes.some((node) => node.data.selected),
	false,
);
assert(
	selectionCaseViews.every((view) =>
		view.graph.nodes.every((node) => {
			const position = selectionLayoutPositions.get(node.id);
			return !position || (node.position.x === position.x && node.position.y === position.y);
		}),
	),
);
assert(
	selectedView.graph.nodes.every(
		(node) =>
			Number.isFinite(node.position.x) && Number.isFinite(node.position.y),
	),
);

const retainedFit = prepareFlowTopologyFit(fullView.graph.nodes, fullView.graph.edges, null);
assert.deepEqual(flowTopologyFitForViewport(retainedFit, "ownership:1440x900", viewports[1]), resizedFitPlan);
assert.deepEqual(topologyTranslateExtentFromBounds(fullBounds, viewports[0]), fullView.translateExtent);

// Hand-computed expectations from fixed positions, not from the helpers under test.
// The child sits at (700, 300) relative to a parent at (100, 50), so its absolute
// origin is (800, 350). A parent offset dropped from the bounds moves `left` and `top`.
const knownParent: FlowTopologyNode = {
	id: "known-parent",
	type: "ownershipResource",
	position: { x: 100, y: 50 },
	width: 220,
	height: 88,
	data: { resource: null, label: "parent", selected: false, connected: false },
};
const knownChild: FlowTopologyNode = {
	id: "known-child",
	parentId: "known-parent",
	type: "ownershipResource",
	position: { x: 700, y: 300 },
	width: 220,
	height: 88,
	data: { resource: null, label: "child", selected: false, connected: false },
};
const knownBounds = getFlowTopologyBounds([knownParent, knownChild]);
assert.deepEqual(knownBounds, { left: 100, top: 50, right: 1020, bottom: 438, width: 920, height: 388 });
const knownFit = prepareFlowTopologyFit([knownParent, knownChild], [], null);
const knownResized = flowTopologyFitForViewport(knownFit, "known:1440x900", viewports[1]);
assert(knownResized);
// The graph fits at native size, so auto-fit must not magnify it.
const knownZoom = 1;
const nearly = (actual: number, expected: number) => assert(Math.abs(actual - expected) < 1e-6, `${actual} != ${expected}`);
nearly(knownResized.viewport.zoom, knownZoom);
nearly(knownResized.viewport.x, 720 - 560 * knownZoom);
nearly(knownResized.viewport.y, 450 - 244 * knownZoom);
// A narrower viewport still fits the full width with 8% padding on each side.
const narrowFit = flowTopologyFitForViewport(knownFit, "known:800x600", { width: 800, height: 600 });
assert(narrowFit);
const narrowZoom = (800 * 0.84) / 920;
nearly(narrowFit.viewport.zoom, narrowZoom);
nearly(narrowFit.viewport.x, 400 - 560 * narrowZoom);
nearly(narrowFit.viewport.y, 300 - 244 * narrowZoom);
// Pan padding is 42% of each viewport side, clamped to 180 to 720. Zoom slack is
// viewport size / 0.12. For 1440x900 that gives x padding 604.8 and slack 12000,
// y padding 378 and slack 7500.
const knownExtent = topologyTranslateExtentFromBounds(knownBounds, viewports[1]);
nearly(knownExtent[0][0], 100 - 604.8 - 12_000);
nearly(knownExtent[0][1], 50 - 378 - 7_500);
nearly(knownExtent[1][0], 1020 + 604.8 + 12_000);
nearly(knownExtent[1][1], 438 + 378 + 7_500);

describe("F07 graph layout and F09 retained topology selection (500 apps / 1k nodes)", () => {
	benchmark("F07 layout construction per selection (50 full rebuilds)", () => {
		for (const selectedId of selectedIds)
			buildFlowTopology(topology, selectedId);
	});

	benchmark("F07 ownership layout (build once)", () => {
		buildFlowTopologyLayout(topology, null);
	});

	benchmark("F09 indexed selection (50 updates)", () => {
		for (const selectedId of selectedIds) {
			applyFlowTopologySelectionWithIndex(layout, selectionIndex, selectedId);
		}
	});

	benchmark("F09 selection + resize (rebuild view, 50 updates)", () => {
		for (const [index, selectedNodeId] of selectedIds.entries()) {
			buildFlowTopologyView(topology, {
				mode: "ownership",
				selectedNodeId,
				showFullTopologyOnSelection: index % 2 === 0,
				expandedStandaloneKinds,
				viewportSize: viewports[index % viewports.length],
			});
		}
	});

	benchmark("F09 selection + resize (retained layout, 50 updates)", () => {
		for (const [index, selectedNodeId] of selectedIds.entries()) {
			buildFlowTopologyViewFromLayoutState(layoutState, {
				mode: "ownership",
				selectedNodeId,
				showFullTopologyOnSelection: index % 2 === 0,
				expandedStandaloneKinds,
				viewportSize: viewports[index % viewports.length],
			});
		}
		for (const { selectedNodeId } of selectionCases) {
			buildFlowTopologyViewFromLayoutState(selectionLayoutState, {
				mode: "networkFlow",
				selectedNodeId,
				showFullTopologyOnSelection: false,
				expandedStandaloneKinds,
				viewportSize: viewports[0],
			});
		}
	});

	benchmark("F10 resize only with retained graph bounds and fit identity", () => {
		for (const [index, viewport] of viewports.entries()) {
			topologyTranslateExtentFromBounds(fullBounds, viewport);
			flowTopologyFitForViewport(retainedFit, String(index), viewport);
		}
	});

	benchmark("F10 full and focused fit plans across viewport geometry", () => {
		buildFlowTopologyFitPlan(
			selectedView.graph.nodes,
			selectedView.graph.edges,
			selectedIds[0] ?? null,
			"ownership:1280x800",
			viewports[0],
		);
		buildFlowTopologyFitPlan(
			fullView.graph.nodes,
			fullView.graph.edges,
			null,
			"ownership:1280x800",
			viewports[0],
		);
		buildFlowTopologyFitPlan(
			fullView.graph.nodes,
			fullView.graph.edges,
			null,
			"ownership:1440x900",
			viewports[1],
		);
		buildFlowTopologyFitPlan(measuredNodes, fullView.graph.edges, null, "measured", viewports[0]);
		buildFlowTopologyFitPlan(unmeasuredNodes, fullView.graph.edges, null, "unmeasured", viewports[0]);
		buildFlowTopologyFitPlan(missingParentNodes, fullView.graph.edges, null, "missing-parent", viewports[0]);
		buildFlowTopologyFitPlan([], [], null, "empty", viewports[0]);
	});
});
