import assert from "node:assert/strict";
import { describe } from "vitest";
import type { FlowTopologyNode } from "@/features/resources/topology-types";
import { buildFlowTopologyLayoutState } from "@/features/resources/topology-view";
import { benchmark } from "./benchmark";
import {
	addStandaloneTopologyResources,
	buildBranchingTopology,
} from "./topology-benchmark-fixtures";

const topology = buildBranchingTopology(250);
const standaloneTopology = addStandaloneTopologyResources(topology);
const collapsedKinds = new Set<string>();
const expandedKinds = new Set(["ConfigMap", "Node"]);
const expandedStandaloneNode = standaloneTopology.nodes.find(
	(node) => node.kind === "ConfigMap",
);
const widget = standaloneTopology.nodes.find((node) => node.kind === "Widget");
assert(widget?.summary.dynamic);
assert(expandedStandaloneNode);
const firstTopologyNode = topology.nodes[0];
if (!firstTopologyNode) throw new Error("Missing topology root fixture node");
const firstPod = topology.nodes.find((node) => node.kind === "Pod");
if (!firstPod) throw new Error("Missing topology Pod fixture node");
const malformedTopology = {
	...topology,
	nodes: [...topology.nodes, firstTopologyNode],
	edges: [
		...topology.edges,
		{
			id: "cycle-to-root",
			source: firstPod.id,
			target: firstTopologyNode.id,
			relation: "owns" as const,
		},
		{
			id: "dangling",
			source: "missing-node",
			target: firstTopologyNode.id,
			relation: "owns" as const,
		},
	],
};
const expandedLayout = buildFlowTopologyLayoutState(
	standaloneTopology,
	"ownership",
	expandedKinds,
	expandedStandaloneNode.id,
);
const selectedStandaloneLayout = buildFlowTopologyLayoutState(
	standaloneTopology,
	"ownership",
	collapsedKinds,
	expandedStandaloneNode.id,
);
const networkLayout = buildFlowTopologyLayoutState(
	standaloneTopology,
	"networkFlow",
	collapsedKinds,
	null,
);
const malformedLayout = buildFlowTopologyLayoutState(
	malformedTopology,
	"ownership",
	collapsedKinds,
	null,
);
const repeatedMalformedLayout = buildFlowTopologyLayoutState(
	malformedTopology,
	"ownership",
	collapsedKinds,
	null,
);
const collapsedLayout = buildFlowTopologyLayoutState(
	standaloneTopology,
	"ownership",
	collapsedKinds,
	null,
);
const collapsedGroupSummary = collapsedLayout.layout.nodes
	.filter((node) => node.type === "standaloneKindGroup")
	.map((node) => ({
		id: node.id,
		kind: node.data.kind,
		count: node.data.count,
		expanded: node.data.expanded,
		position: node.position,
	}));
const expandedGroupSummary = expandedLayout.layout.nodes
	.filter((node) => node.type === "standaloneKindGroup")
	.map((node) => ({
		id: node.id,
		kind: node.data.kind,
		count: node.data.count,
		expanded: node.data.expanded,
		position: node.position,
	}));
const repeatedExpandedLayout = buildFlowTopologyLayoutState(
	standaloneTopology,
	"ownership",
	expandedKinds,
	expandedStandaloneNode.id,
);
const repeatedExpandedGroupSummary = repeatedExpandedLayout.layout.nodes
	.filter((node) => node.type === "standaloneKindGroup")
	.map((node) => ({
		id: node.id,
		kind: node.data.kind,
		count: node.data.count,
		expanded: node.data.expanded,
		position: node.position,
	}));
const repeatedCollapsedGroupSummary = buildFlowTopologyLayoutState(
	standaloneTopology,
	"ownership",
	collapsedKinds,
	null,
).layout.nodes
	.filter((node) => node.type === "standaloneKindGroup")
	.map((node) => ({
		id: node.id,
		kind: node.data.kind,
		count: node.data.count,
		expanded: node.data.expanded,
		position: node.position,
	}));

assert.equal(topology.nodes.length, 2_100);
assert.equal(topology.edges.length, 1_750);
assert.equal(standaloneTopology.nodes.length, topology.nodes.length + 2);
assert.equal(
	new Set(topology.nodes.map((node) => node.summary.createdAt)).size,
	1,
);
assert.deepEqual(collapsedGroupSummary, repeatedCollapsedGroupSummary);
assert.deepEqual(expandedGroupSummary, repeatedExpandedGroupSummary);
assert(
	collapsedGroupSummary.every((group) => group.expanded === false),
);
assert.equal(
	collapsedGroupSummary.find((group) => group.kind === "ConfigMap")?.count,
	100,
);
assert.equal(collapsedGroupSummary.find((group) => group.kind === "Node")?.count, 1);
for (const { layout } of [collapsedLayout, expandedLayout, selectedStandaloneLayout]) {
	const cards: FlowTopologyNode[] = layout.nodes.filter((node) => node.id === widget.id);
	assert.equal(cards.length, 1);
	assert.equal(cards[0]?.type, "ownershipResource");
	assert.equal(cards[0]?.parentId, undefined);
	assert(!layout.nodes.some((node) => node.type === "standaloneKindGroup" && node.data.kind === "Widget"));
}
for (const kind of expandedKinds) {
	assert.equal(expandedGroupSummary.find((group) => group.kind === kind)?.expanded, true);
}
assert.equal(
	selectedStandaloneLayout.layout.nodes.find(
		(node) => node.type === "standaloneKindGroup" && node.data.kind === "ConfigMap",
	)?.data.expanded,
	true,
);
assert.equal(
	selectedStandaloneLayout.layout.nodes.find(
		(node) => node.type === "standaloneKindGroup" && node.data.kind === "Node",
	)?.data.expanded,
	false,
);
assert(networkLayout.layout.nodes.every((node) => node.data.showPortHints));
assert.equal(
	networkLayout.layout.nodes.some((node) => node.type === "standaloneKindGroup"),
	false,
);
assert(
	malformedLayout.layout.nodes.every(
		(node) =>
			Number.isFinite(node.position.x) && Number.isFinite(node.position.y),
	),
);
assert(
	malformedLayout.layout.edges.every(
		(edge) =>
			malformedLayout.layout.nodes.some((node) => node.id === edge.source) &&
			malformedLayout.layout.nodes.some((node) => node.id === edge.target),
	),
);
assert.equal(
	new Set(malformedLayout.layout.nodes.map((node) => node.id)).size,
	malformedLayout.layout.nodes.length,
);
assert(
	malformedLayout.layout.nodes.every(
		(node, index) =>
			JSON.stringify({ id: node.id, parentId: node.parentId, position: node.position }) ===
				JSON.stringify({
					id: repeatedMalformedLayout.layout.nodes[index]?.id,
					parentId: repeatedMalformedLayout.layout.nodes[index]?.parentId,
					position: repeatedMalformedLayout.layout.nodes[index]?.position,
				}),
	),
);
assert.equal(
	malformedLayout.layout.edges.some((edge) => edge.id === "dangling"),
	false,
);

describe("F07 branching layout with folded F08 standalone and network branches", () => {
	benchmark("F07 production ownership layout state for branching graph", () => {
		buildFlowTopologyLayoutState(topology, "ownership", collapsedKinds, null);
	});

	benchmark("F08 collapsed standalone groups", () => {
		buildFlowTopologyLayoutState(
			standaloneTopology,
			"ownership",
			collapsedKinds,
			null,
		);
	});

	benchmark("F08 expanded standalone group and selected standalone node", () => {
		buildFlowTopologyLayoutState(
			standaloneTopology,
			"ownership",
			expandedKinds,
			expandedStandaloneNode.id,
		);
		buildFlowTopologyLayoutState(
			standaloneTopology,
			"ownership",
			collapsedKinds,
			expandedStandaloneNode.id,
		);
	});

	benchmark("F08 network-flow layout", () => {
		buildFlowTopologyLayoutState(
			standaloneTopology,
			"networkFlow",
			collapsedKinds,
			null,
		);
	});

	benchmark("F07 duplicate node and dangling edge normalization", () => {
		buildFlowTopologyLayoutState(
			malformedTopology,
			"ownership",
			collapsedKinds,
			null,
		);
	});
});
