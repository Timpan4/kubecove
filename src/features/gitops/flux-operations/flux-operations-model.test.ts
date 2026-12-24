import { afterEach, expect, test } from "bun:test";
import type { FluxRemediation } from "@/lib/flux-operations-types";
import { configureFluxOperations, fluxOperationStateMock, fluxOperationUid } from "@/lib/tauri-dev-mock-flux-operations";
import type { ResourceSummary } from "@/lib/types";
import { blockedReason, fluxOperationTarget, isFluxObject, remediationText, shownOperations } from "./flux-operations-model";

const release: ResourceSummary = { cluster: "mock-dev", kind: "HelmRelease", apiVersion: "helm.toolkit.fluxcd.io/v2", name: "metrics-gateway", namespace: "flux-system", age: "1d", health: "healthy", dynamic: true };
const uid = fluxOperationUid("HelmRelease", "metrics-gateway");

afterEach(() => configureFluxOperations("base"));

test("a target needs a Flux kind and the exact object's UID", () => {
	expect(fluxOperationTarget(release, uid)?.uid).toBe(uid);
	expect(fluxOperationTarget(release, undefined)).toBeNull();
	expect(fluxOperationTarget({ ...release, namespace: null }, uid)).toBeNull();
	expect(isFluxObject({ ...release, apiVersion: "helm.example.com/v2" })).toBe(false);
	expect(isFluxObject({ ...release, apiVersion: undefined })).toBe(false);
});

test("only Suspend or Resume shows", () => {
	const target = fluxOperationTarget(release, uid);
	if (!target) throw new Error("no target");
	const labels = () => shownOperations(fluxOperationStateMock(target)).map(({ operation }) => operation);
	configureFluxOperations("active");
	expect(labels()).toEqual(["reconcile", "suspend"]);
	configureFluxOperations("suspended");
	expect(labels()).toEqual(["reconcile", "resume"]);
});

test("a blocked operation names the object's state before the permission", () => {
	const permission = { allowed: false, reason: "patch is denied", requiredPermission: "patch helmreleases" };
	const row = { operation: "reconcile" as const, available: false, permission };
	expect(blockedReason({ ...row, blockedReason: "Resume it first." })).toBe("Resume it first.");
	expect(blockedReason(row)).toBe("patch is denied");
	expect(blockedReason({ ...row, available: true })).toBeNull();
});

test("remediation says what happens to the last failure", () => {
	const base: FluxRemediation = { strategy: "RemediateOnFailure", retries: 0, remediation: "rollback", remediateLastFailure: false };
	expect(remediationText(base)).toBe("No retries. The failure is left as it is.");
	expect(remediationText({ ...base, retries: -1 })).toBe("Unlimited retries, rollback before each.");
	expect(remediationText({ ...base, retries: 1, remediateLastFailure: true })).toBe("1 retry, rollback before each and after the last failure.");
});
