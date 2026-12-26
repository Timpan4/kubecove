import { expect, test } from "bun:test";
import { res } from "@/lib/tauri-dev-mock-data";
import type { ResourceSummary } from "@/lib/types";
import { bulkActions, bulkIntent, currentSelection, selectionRange, setSelected } from "./resource-selection";

const pod = (name: string, extra: Partial<ResourceSummary> = {}) => res("Pod", name, "payments", "healthy", "1/1", "Running", 0, "none", { uid: `uid-${name}`, ...extra });
const deployment = (name: string) => res("Deployment", name, "payments", "healthy", "1/1", "Ready", 0, "none", { uid: `uid-${name}` });
const none = new Map<string, ResourceSummary>();
const names = (selection: ReadonlyMap<string, ResourceSummary>) => [...selection.values()].map(({ name }) => name);

test("an object that was replaced under the same name is not picked", () => {
	const selection = setSelected(none, [pod("a"), pod("b")], true);
	expect(names(currentSelection(selection, [pod("a", { uid: "new" }), pod("b")]))).toEqual(["b"]);
	const rows = [...selection.values()];
	expect(currentSelection(selection, rows)).toBe(selection);
	expect([...currentSelection(selection, [pod("a", { status: "Failed" }), pod("b")]).values()][0]?.status).toBe("Failed");
});

test("the same object name in two contexts is two picks, and they share no action", () => {
	const selection = setSelected(none, [pod("a", { uid: "same" }), pod("a", { uid: "same", cluster: "other" })], true);
	expect(selection.size).toBe(2);
	expect(bulkActions([...selection.values()])).toEqual({ actions: [], reason: "Pick objects of one context. A Plan runs in one context." });
});

test("a range runs in table order, and rows without a UID stay out", () => {
	const rows = [pod("a"), pod("b", { uid: undefined }), pod("c"), pod("d")];
	const [, , c] = rows;
	if (!c) throw new Error("missing row");
	const anchor = [...setSelected(none, rows.slice(0, 1), true).keys()][0] ?? null;
	expect(names(setSelected(none, selectionRange(rows, anchor, c), true))).toEqual(["a", "c"]);
	expect(selectionRange(rows, "gone", c)).toEqual([c]);
});

test("only actions of every picked object are offered", () => {
	const labels = (...rows: ResourceSummary[]) => bulkActions(rows).actions.map(({ label }) => label);
	expect(labels(deployment("a"), deployment("b"))).toEqual(["Restart", "Pause rollout", "Resume rollout", "Delete"]);
	expect(labels(deployment("a"), pod("b"))).toEqual(["Delete"]);
	expect(labels(pod("a"), res("Secret", "s", "payments", "unknown", undefined, undefined, 0, "none", { uid: "s" }))).toEqual([]);
	expect(labels(pod("a", { dynamic: true, apiVersion: "example.com/v1" }))).toEqual([]);
});

test("targets follow the table, and picked rows it does not show still go along", () => {
	const [a, b, c] = [pod("a"), pod("b"), pod("c")];
	const intent = bulkIntent("delete", setSelected(none, [c, b, a], true), [a, b]);
	expect(intent.source === "bulkAction" && intent.targets).toEqual([a, b, c].map(({ name }) => ({ apiVersion: "v1", kind: "Pod", namespace: "payments", name, uid: `uid-${name}` })));
});
