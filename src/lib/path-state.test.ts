import {
	decodePathStateSnapshot,
	defaultPathStateSnapshot,
	defaultWorkspaceSnapshot,
	encodePathStateSnapshot,
	parsePathStateHash,
	pathForPathState,
	sanitizePathStateTreeNode,
} from "./path-state";

declare function describe(name: string, fn: () => void): void;
declare function test(name: string, fn: () => void): void;
declare function expect<T>(actual: T): {
	toBe<Expected>(expected: Expected): void;
	toEqual<Expected>(expected: Expected): void;
};

describe("path state sanitization", () => {
	test("restores the new pages and views from the hash and the session", () => {
		for (const [viewMode, node] of [
			["fleet", { type: "section", section: "fleet" }],
			["manifests", { type: "section", section: "manifests" }],
			["argo", { type: "kind", section: "argo", group: "gitops:definitions", kind: "Definitions" }],
			["helm", { type: "kind", section: "helm", kind: "Install chart" }],
		] as const) {
			const snapshot = { ...defaultPathStateSnapshot(), workspace: { ...defaultWorkspaceSnapshot("ops"), viewMode, selectedNode: node } };
			expect(parsePathStateHash(pathForPathState(snapshot))?.workspace?.viewMode).toBe(viewMode);
			const restored = decodePathStateSnapshot(encodePathStateSnapshot(snapshot))?.workspace;
			expect(restored?.viewMode).toBe(viewMode);
			expect(restored?.selectedNode?.kind).toBe("kind" in node ? node.kind : undefined);
		}
	});

	test("drops invalid tree nodes", () => {
		expect(sanitizePathStateTreeNode({ type: "kind", kind: "Pod" })).toBe(null);
	});

	test("restores legacy discovered resource kinds without short names", () => {
		expect(
			sanitizePathStateTreeNode({
				type: "kind",
				section: "discovered",
				resourceKind: {
					group: "example.com",
					version: "v1",
					apiVersion: "example.com/v1",
					kind: "Widget",
					plural: "widgets",
					namespaced: true,
				},
			})?.resourceKind?.shortNames,
		).toEqual([]);
	});

	test("preserves the revision detail tab", () => {
		const snapshot = decodePathStateSnapshot(
			JSON.stringify({
				version: 1,
				runtime: "svelte",
				launcherView: "workspaces",
				workspace: {
					workspaceId: "workspace-a",
					detail: { activeTab: "revisions" },
				},
			}),
		);

		expect(snapshot?.workspace?.detail?.activeTab).toBe("revisions");
	});

	test("falls back invalid workspace path filters", () => {
		const snapshot = decodePathStateSnapshot(
			JSON.stringify({
				version: 1,
				runtime: "svelte",
				launcherView: "workspaces",
				workspace: {
					workspaceId: "workspace-a",
					viewMode: "wat",
					selectedNode: { type: "kind", kind: "Pod" },
					expandedSections: ["one", 2, "two"],
					resourceInitialHealthFilter: "broken",
					resourceNamespaceOverride: ["default", false],
				},
			}),
		);

		expect(snapshot?.workspace?.viewMode).toBe("overview");
		expect(snapshot?.workspace?.selectedNode).toBe(null);
		expect(snapshot?.workspace?.expandedSections).toEqual(["one", "two"]);
		expect(snapshot?.workspace?.resourceInitialHealthFilter).toBe("all");
		expect(snapshot?.workspace?.resourceNamespaceOverride).toEqual(["default"]);
	});
});
