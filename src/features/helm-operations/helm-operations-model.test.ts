import { describe, expect, test } from "bun:test";
import type { HelmOperationRun } from "@/lib/helm-operations-types";
import { arrangeObjects, chartFileError, FOLD_FROM, lostRun, MAX_CHART_FILE, problemText, recordLine, runStatus, valueProblems, valueText } from "./helm-operations-model";

const object = { apiVersion: "v1", kind: "Service", namespace: "shop", name: "web" };
const run: HelmOperationRun = {
	runId: "run", target: { clusterContext: "dev", namespace: "shop", name: "web" }, operation: "upgrade", state: "completed", message: "Every change was accepted.",
	record: { revision: 2, status: "deployed", state: "applied" },
	items: [{ id: "a", operation: "apply", target: object, state: "applied" }],
	hooks: [{ id: "h", event: "postUpgrade", target: object, state: "applied" }],
	crds: [], startedAt: "2026-06-29T10:00:00Z",
};

describe("what a run claims", () => {
	test("completed needs every step and the release record", () => {
		expect(runStatus(run).label).toBe("Completed");
		for (const state of ["unconfirmed", "failed", "notStarted", "pending"] as const) {
			expect(runStatus({ ...run, items: [{ ...run.items[0], state }] })).toMatchObject({ label: "Partly done", tone: "warning" });
			expect(runStatus({ ...run, hooks: [{ ...run.hooks[0], state }] }).label).toBe("Partly done");
			expect(runStatus({ ...run, record: { ...run.record, state } }).label).toBe("Partly done");
		}
	});
	test("a record whose write is not confirmed does not show its status", () => {
		expect(recordLine({ revision: 2, status: "deployed", state: "applied" }).label).toBe("Deployed");
		expect(recordLine({ revision: 2, status: "deployed", state: "unconfirmed" }).label).toBe("Unconfirmed");
	});
	test("a lost run keeps known results and leaves the rest unconfirmed", () => {
		const lost = lostRun({ ...run, state: "running", hooks: [{ ...run.hooks[0], state: "running" }] });
		expect(lost.items[0].state).toBe("applied");
		expect(lost.hooks[0].state).toBe("unconfirmed");
		expect(runStatus(lost, true).label).toBe("Result not known");
	});
});

test("a hidden value never shows a side that came with it", () => {
	expect(valueText({ path: "p", change: "changed", before: "old", after: "new", redacted: true })).toBe("Changed, value hidden");
	expect(valueText({ path: "p", change: "changed", after: "new", redacted: false })).toBe("Changed");
});

test("a long list puts the changes first, and a short one keeps the execution order", () => {
	const same = (item: string) => item === "same";
	expect(arrangeObjects(["same", "change"], same)).toEqual({ shown: ["same", "change"], unchanged: [] });
	const long = [...Array<string>(FOLD_FROM - 1).fill("same"), "change"];
	expect(arrangeObjects(long, same)).toMatchObject({ shown: ["change"], unchanged: { length: FOLD_FROM - 1 } });
});

test("schema errors point at the value, also in lists and escaped keys", () => {
	const values = "replicaCount: three\ningress:\n  hosts:\n    - name: a\n    - name: 5\n  a/b: x\n";
	const message = "values don't meet the specifications of the schema(s):\nweb:\n- at '/replicaCount': got string, want integer\n- at '/ingress/hosts/1/name': got number, want string\n- at '/ingress/a~1b': bad\n- at '/image/tag': got null, want string";
	const problems = valueProblems(message, values);
	expect(problems.map(({ line }) => line)).toEqual([1, 5, 6, undefined]);
	expect(problems.slice(0, 2).map(({ range }) => range && values.slice(...range))).toEqual(["replicaCount: three", "name: 5"]);
	expect(problemText(problems[3])).toContain("image.tag: got null, want string. It is not in this document");
	expect(valueProblems("The chart refuses these values.", values)).toEqual([{ path: "values", message: "The chart refuses these values." }]);
});

test("a chart file that the server would refuse is stopped before it is read", () => {
	expect(chartFileError({ name: "web-1.0.0.tgz", size: MAX_CHART_FILE })).toBeNull();
	expect(chartFileError({ name: "web-1.0.0.tgz", size: MAX_CHART_FILE + 1 })).toContain("1.4 MB");
	expect(chartFileError({ name: "values.yaml", size: 10 })).toContain(".tgz");
});
