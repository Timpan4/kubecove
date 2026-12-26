import { expect, test } from "bun:test";
import type { PlanItemOutcome, PlanItemOutcomeState } from "@/lib/plans-types";
import { planPreviewMock } from "@/lib/tauri-dev-mock-plans";
import { confirmLabel, DRAIN_DEFAULTS, drainOptions, itemDiff, lostRunItems, runSummary } from "./plan-model";

const items = (...states: PlanItemOutcomeState[]) => states.map((state, index): PlanItemOutcome => ({ id: String(index), operation: "delete", target: { apiVersion: "v1", kind: "Pod", name: "pod" }, state }));

test("a run is completed only when every object is settled", () => {
	expect(runSummary({ state: "completed" }, items("applied", "unchanged", "excluded")).title).toBe("Completed");
	expect(runSummary({ state: "completed" }, items("applied", "failed")).title).toBe("Partly applied");
	expect(runSummary({ state: "completed" }, items("applied", "unconfirmed")).title).toBe("Some results are unconfirmed");
	expect(runSummary({ state: "partial" }, items("failed", "notStarted")).title).toBe("Nothing was applied");
	const lost = lostRunItems(items("applied", "running", "pending"));
	expect(runSummary({ state: "running" }, lost, true)).toMatchObject({ title: "Result not known", counts: "1 applied, 2 unconfirmed" });
});

test("the confirm label counts what is sent", () => {
	const preview = planPreviewMock({ clusterContext: "mock-dev", intent: { source: "nodeDrain", node: "node", uid: "uid", options: { deleteEmptyDirData: true, ignoreDaemonSets: true } } });
	expect(confirmLabel(preview)).toBe("Cordon Node and evict 3 Pods");
	expect(confirmLabel({ ...preview, items: preview.items.slice(1, 2) })).toBe("Evict 1 Pod");
});

test("a withheld side of a diff is not shown as empty", () => {
	const [item] = planPreviewMock({ clusterContext: "mock-dev", intent: { source: "bulkAction", action: "restart", targets: [{ apiVersion: "apps/v1", kind: "Deployment", name: "api", uid: "uid" }] } }).items;
	if (!item) throw new Error("The mock returned no item");
	expect(itemDiff(item)).not.toBeNull();
	expect(itemDiff({ ...item, afterYaml: undefined })).toBeNull();
	expect(itemDiff({ ...item, beforeYaml: undefined })).toBeNull();
});

test("drain numbers are whole seconds, and an empty one is left out", () => {
	expect(drainOptions(DRAIN_DEFAULTS).options).toEqual({ ignoreDaemonSets: true, deleteEmptyDirData: false, evictUnmanaged: false });
	expect(drainOptions({ ...DRAIN_DEFAULTS, gracePeriod: "30", podTimeout: "3600" }).options).toMatchObject({ gracePeriodSeconds: 30, podTimeoutSeconds: 3600 });
	for (const wrong of ["0", "-1", "1.5", "1e3", "soon"]) expect(drainOptions({ ...DRAIN_DEFAULTS, gracePeriod: wrong }).options).toBeNull();
	for (const wrong of ["0", "3601"]) expect(drainOptions({ ...DRAIN_DEFAULTS, podTimeout: wrong }).options).toBeNull();
});
