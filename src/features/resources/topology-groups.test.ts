import { describe, expect, test } from "bun:test";
import contract from "../../../tests/fixtures/kubernetes/topology-groups-contract.json";
import { mockTopologyWorkloads } from "@/lib/tauri-dev-mock-topology-groups";
import type { ResourceSummary, ResourceTopology, TopologyNode } from "@/lib/types";
import { branchMask, countTopologyGroups, groupMatcher, namespaceWorkloads, OTHER_WORKLOAD, topologyBranch, topologyGroupIndex } from "./topology-groups";

type Identity = (string | null)[];

function summary([kind, namespace, name]: Identity, cluster = "dev"): ResourceSummary {
	return { kind: kind ?? "", cluster, name: name ?? "", namespace, age: "1m", health: "healthy" };
}
function topologyOf(nodes: Identity[], owners: string[][], references: string[][], id: (node: Identity) => string): ResourceTopology {
	const graphNodes = nodes.map((node): TopologyNode => ({
		id: id(node), kind: node[0] ?? "", name: node[2] ?? "", namespace: node[1], health: "healthy", selectable: true, summary: summary(node),
		references: references.filter(([user]) => user === id(node)).map(([, target]) => ({ target, usage: "files" })),
	}));
	const edges = owners.map(([source, target]) => ({ id: `${source}>${target}`, source, target, relation: "owns" as const }));
	return { nodes: graphNodes, edges, workloads: mockTopologyWorkloads({ nodes: graphNodes, edges }), warnings: [] };
}

describe("workload assignment", () => {
	for (const item of contract.workloads) {
		test(item.name, () => {
			expect(topologyOf(item.nodes, item.owners, item.references, (node) => node[2] ?? "").workloads).toEqual(item.expected);
		});
	}
});

describe("group counts", () => {
	const { groups: fixture } = contract;
	const index = topologyGroupIndex(topologyOf(fixture.nodes, fixture.owners, [], (node) => `${node[0]}/${node[2]}`));
	if (!index) throw new Error("The fixture has no groups");
	const scoped = fixture.rows.map((row) => summary(row));
	// Another context's row of the same name must not count.
	scoped.push(summary(["Deployment", "shop", "web"], "other"));
	const filtered = [...fixture.filtered.map((row) => scoped[row]), scoped[scoped.length - 1]];
	const failures = fixture.denied.map(([kind, namespace]) => ({
		clusterContext: "dev", request: { kind, namespace }, error: { kind: "forbidden" as const, message: "forbidden" },
	}));
	const groups = countTopologyGroups(index, "dev", scoped, filtered, failures);

	test("follow the shared contract, with a denied namespace", () => {
		expect(groups.namespaces.map(({ namespace, objects, hidden, denied }) => ({ namespace, objects, hidden, denied }))).toEqual(fixture.expected.namespaces);
		expect(namespaceWorkloads(groups, "shop").map(({ kind, name, objects, hidden }) => ({ kind, name, objects, hidden }))).toEqual(fixture.expected.shop);
	});

	test("equal the rows the table keeps for each group", () => {
		for (const { namespace, objects } of groups.namespaces) {
			expect(filtered.filter(groupMatcher(index, "dev", { namespace, workload: null }))).toHaveLength(objects);
			for (const group of namespaceWorkloads(groups, namespace)) {
				const workload = group.head < 0 ? OTHER_WORKLOAD : index.topology.nodes[group.head].id;
				expect(filtered.filter(groupMatcher(index, "dev", { namespace, workload }))).toHaveLength(group.objects);
			}
		}
	});

	test("a workload that is gone keeps no rows", () => {
		expect(filtered.filter(groupMatcher(index, "dev", { namespace: "shop", workload: "Deployment/gone" }))).toEqual([]);
	});
});

test("a branch draws its workload and what it uses, and nothing else", () => {
	const topology = topologyOf(
		[["Deployment", "shop", "web"], ["Pod", "shop", "web-a"], ["Deployment", "shop", "api"], ["ConfigMap", "shop", "shared"]],
		[["web", "web-a"]], [["web", "shared"], ["api", "shared"]], (node) => node[2] ?? "",
	);
	const index = topologyGroupIndex(topology);
	if (!index) throw new Error("The fixture has no groups");
	const rows = topology.nodes.map((node) => node.summary);
	const branch = topologyBranch(countTopologyGroups(index, "dev", rows, rows, []), branchMask(index, 0));
	expect(branch.topology.nodes.map((node) => node.name)).toEqual(["web", "web-a", "shared"]);
	expect(branch.topology.edges).toHaveLength(1);
	expect(branch.rows.map((row) => row.name)).toEqual(["web", "web-a", "shared"]);
});
