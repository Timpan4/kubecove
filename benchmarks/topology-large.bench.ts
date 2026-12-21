import assert from "node:assert/strict";
import { describe } from "vitest";
import {
	buildFlowTopologyLayoutState,
	buildFlowTopologyViewFromLayoutState,
} from "@/features/resources/topology-view";
import { benchmark } from "./benchmark";
import { buildOwnershipTopology, buildSharedConfigTopology } from "./topology-benchmark-fixtures";

const topology = buildOwnershipTopology(2_000);
const selectedIds = topology.nodes
	.filter((node) => node.kind === "Pod")
	.slice(0, 20)
	.map((node) => node.id);
const expandedStandaloneKinds = new Set<string>();
const viewportSize = { width: 1440, height: 900 };
const layoutState = buildFlowTopologyLayoutState(
	topology,
	"ownership",
	expandedStandaloneKinds,
	null,
);

assert.equal(topology.nodes.length, 4_000);
assert.equal(selectedIds.length, 20);

describe("F07 large ownership layout (2k apps / 4k nodes)", () => {
	benchmark("F07 layout state construction including selection index", () => {
		buildFlowTopologyLayoutState(
			topology,
			"ownership",
			expandedStandaloneKinds,
			null,
		);
	});

	benchmark("F09 retained selection and viewport extent (20 updates)", () => {
		for (const [index, selectedNodeId] of selectedIds.entries()) {
			buildFlowTopologyViewFromLayoutState(layoutState, {
				mode: "ownership",
				selectedNodeId,
				showFullTopologyOnSelection: index % 2 === 0,
				expandedStandaloneKinds,
				viewportSize,
			});
		}
	});
});

describe("Shared configuration across 2k ownership trees", () => {
	const shared = buildSharedConfigTopology(2_000);
	const prepare = () => buildFlowTopologyLayoutState(shared, "ownership", expandedStandaloneKinds, null);
	const state = prepare();
	const config = shared.nodes.find((resource) => resource.kind === "ConfigMap");
	assert.ok(config);
	const focus = () => buildFlowTopologyViewFromLayoutState(state, {
		mode: "ownership",
		selectedNodeId: config.id,
		showFullTopologyOnSelection: false,
		expandedStandaloneKinds,
		viewportSize,
	});
	assert.equal(focus().graph.nodes.length, 41);
	benchmark("Index shared references and place one card per ConfigMap", prepare);
	benchmark("Focus the 20 branches consuming one ConfigMap", focus);
});
