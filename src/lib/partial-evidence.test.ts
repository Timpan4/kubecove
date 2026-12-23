import { expect, test } from "bun:test";
import type { DeliveryGap } from "./delivery-types";
import { rolloutPartial, storagePartial, workloadPartial } from "./partial-evidence";
import type { RolloutGap } from "./rollout-types";
import type { StorageClaimDiagnosis } from "./storage-diagnosis";

// The cases of the tests in `rust/gpui/src/inspector/partial.rs`.

test("a workload diagnosis names the one read that is missing", () => {
	const gap = (reason: DeliveryGap["reason"], message: string, kind?: string): DeliveryGap =>
		({ reason, message, ...(kind && { object: { cluster: "c", kind, name: "n" } }) });
	const nodes = gap("denied", "Nodes: you have no permission.");
	expect(workloadPartial([])).toBeUndefined();
	expect(workloadPartial([nodes])).toBe("Partial · Nodes denied");
	expect(workloadPartial([gap("unavailable", "Nodes: the read failed.")])).toBe("Partial · Nodes not read");
	expect(workloadPartial([gap("truncated", "Pods in all namespaces, for the requests on each node: more than 5000 exist, so they are not summed.")])).toBe("Partial · Pods truncated");
	expect(workloadPartial([gap("denied", "FailedScheduling Events of Pod web-1: you have no permission.")])).toBe("Partial · Events denied");
	expect(workloadPartial([gap("denied", "ResourceQuota compute: you have no permission.", "ResourceQuota")])).toBe("Partial · ResourceQuota denied");
	expect(workloadPartial([nodes, gap("denied", "HorizontalPodAutoscalers: you have no permission.")])).toBe("Partial");
	// These are not one failed read, so no kind is blamed.
	expect(workloadPartial([gap("missing", "1 of 2 failed Pods no longer exist. Their exit codes and logs are gone from the cluster.")])).toBe("Partial");
	expect(workloadPartial([gap("truncated", "Showing the 5 newest of 9 Pods with failures.")])).toBe("Partial");
	expect(workloadPartial([gap("unavailable", "Pod requests: an amount in the Pod spec could not be parsed.")])).toBe("Partial");
});

test("a rollout diagnosis names the kind it could not read", () => {
	const gap = (kind: string, status: RolloutGap["status"]): RolloutGap => ({ kind, status, message: "" });
	expect(rolloutPartial([])).toBeUndefined();
	expect(rolloutPartial([gap("Event", "denied")])).toBe("Partial · Events denied");
	expect(rolloutPartial([gap("ReplicaSet", "failed")])).toBe("Partial · ReplicaSets not read");
	expect(rolloutPartial([gap("ReplicaSet", "denied"), gap("Event", "denied")])).toBe("Partial");
	expect(rolloutPartial([gap("ReplicaSet", "missing")])).toBe("Partial");
});

test("a storage diagnosis names one kind across its claims", () => {
	const claim = (...unknown: [string, string][]): StorageClaimDiagnosis => ({
		claim: { object: { apiVersion: "v1", kind: "PersistentVolumeClaim", namespace: "n", name: "data", uid: null }, state: "read" },
		phase: "Bound", binding: "unverified", findings: [], configured: [], observed: [],
		unknown: unknown.map(([label, value]) => ({ label, value })),
		volume: null, storageClass: null, consumers: [], consumersState: "read", events: [],
	});
	const partial = (claims: StorageClaimDiagnosis[], omittedClaims = 0) => storagePartial({ claims, omittedClaims });
	const volume = claim(["PersistentVolume pv-a", "Permission denied to get persistentvolumes."]);
	expect(partial([claim()])).toBeUndefined();
	expect(partial([volume, volume])).toBe("Partial · PersistentVolumes denied");
	expect(partial([claim(["Claim Events", "Could not list events."], ["Mount Events", "Could not list events."])])).toBe("Partial · Events not read");
	expect(partial([claim(["Pods using the claim", "Only part of the pods list was read."])])).toBe("Partial · Pods truncated");
	expect(partial([claim(["PersistentVolumeClaim data", "Permission denied to get persistentvolumeclaims."])])).toBe("Partial · PersistentVolumeClaims denied");
	expect(partial([claim(["Default StorageClass", "Permission denied to list storageclasses."])])).toBe("Partial · StorageClasses denied");
	expect(partial([volume, claim(["StorageClass fast", "Permission denied to get storageclasses."])])).toBe("Partial");
	expect(partial([claim()], 3)).toBe("Partial · Claims truncated");
});
