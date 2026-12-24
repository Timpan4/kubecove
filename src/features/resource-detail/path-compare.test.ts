import { expect, test } from "bun:test";
import type { PathFinding, RequestPath, ResourceSummary } from "@/lib/types";
import { comparePaths, pathOutcome, pathSideRead } from "./path-compare";

const path = (clusterContext: string, pods: string, findings: PathFinding[] = []): RequestPath => ({
	clusterContext, kind: "Service", namespace: "shop", name: "web", uid: "svc", readAt: "", routes: [], omittedRoutes: 0, omittedServices: 0,
	services: [{
		service: { apiVersion: "v1", kind: "Service", namespace: "shop", name: "web", uid: "svc", detail: null },
		serviceType: "ClusterIP", note: null, summary: "summary", findings, steps: [{ label: "Pods", value: pods, objects: [], omitted: 0 }],
	}],
});
const read = (value: RequestPath) => ({ kind: "read", path: value }) as const;
const denied: PathFinding = { code: "readIncomplete", severity: "unverified", message: "Pods could not be listed", next: null };

test("only parts that state something else differ", () => {
	const ready = read(path("a", "1 matched, 1 ready"));
	expect(comparePaths(ready, read(path("b", "0 matched")))).toEqual({
		headline: "1 part of the configured path differs.",
		differences: [{ label: "Pods", left: "1 matched, 1 ready", right: "0 matched" }],
	});
	expect(comparePaths(ready, ready)).toEqual({ headline: "No difference found on the configured path.", differences: [] });
});

test("the same denied read on both sides is no proof of the same path", () => {
	const side = path("a", "Unverified: permission denied", [denied]);
	expect(comparePaths(read(side), read(side))?.headline).toBe(
		"No difference found on the configured path. Some parts could not be read, so more can differ.");
	expect(pathOutcome(side)).toEqual(["summary", "Pods could not be listed"]);
});

test("a failed or replaced copy is not compared", () => {
	const row: ResourceSummary = { kind: "Service", cluster: "a", namespace: "shop", name: "web", uid: "before", age: "", health: "unknown", healthAssessment: null };
	const replaced = pathSideRead(row, path("a", "0 matched"));
	expect(replaced.kind).toBe("failed");
	expect(pathSideRead({ ...row, uid: "svc" }, path("a", "0 matched")).kind).toBe("read");
	expect(comparePaths(replaced, read(path("b", "0 matched")))?.differences).toEqual([]);
	expect(comparePaths({ kind: "loading" }, replaced)).toBeNull();
});
