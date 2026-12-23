import { expect, test } from "bun:test";
import type { JsonObject, ResourceSummary } from "@/lib/types";
import { diagnosisApplies } from "./workload-diagnosis";

const applies = (kind: string, ready: string, status: JsonObject, deleting = false) =>
	diagnosisApplies({ kind, ready, cluster: "c", name: "n", namespace: "ns", age: "1m", health: "unknown" } satisfies ResourceSummary, status, deleting);
const is = (type: string, status: string) => [{ type, status }];
const pending = (status: string) => ({ phase: "Pending", conditions: is("PodScheduled", status) });

// The cases of the test in `details_tab/diagnosis/blocks.rs`.
test("only a state the diagnosis explains starts a read", () => {
	expect(applies("Pod", "0/1", pending("False"))).toBe(true);
	expect(applies("Pod", "0/1", pending("True"))).toBe(false);
	expect(applies("Pod", "0/1", pending("False"), true)).toBe(false);
	expect(applies("Pod", "1/1", { phase: "Running" })).toBe(false);
	// Pods that exist but are not ready belong to the rollout, not to refused creation.
	expect(applies("Deployment", "0/2", { replicas: 2 })).toBe(false);
	expect(applies("Deployment", "0/2", {})).toBe(true);
	expect(applies("Deployment", "2/3", { replicas: 3, conditions: is("ReplicaFailure", "True") })).toBe(true);
	expect(applies("Deployment", "0/0", {})).toBe(false);
	expect(applies("Job", "0/1", { failed: 1, active: 1 })).toBe(true);
	expect(applies("Job", "0/1", { active: 1 })).toBe(false);
	expect(applies("Job", "1/1", { conditions: is("Complete", "True") })).toBe(false);
	expect(applies("Service", "", {})).toBe(false);
});
