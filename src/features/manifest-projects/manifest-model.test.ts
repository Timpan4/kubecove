import { describe, expect, test } from "bun:test";
import type { ManifestLiveComparison, ManifestPart, ManifestProjectInspection } from "@/lib/manifest-projects-types";
import { compareManifestEntriesMock, inspectManifestProjectMock, mockPickedProject } from "@/lib/tauri-dev-mock-manifest-projects";
import { compareChoices, comparisonVerdict, partValue, planBlocker } from "./manifest-model";

const { files } = mockPickedProject;
const inspection = inspectManifestProjectMock({ files });

describe("what a preview may claim", () => {
	test("only three available versions without a different field match", () => {
		const part: ManifestPart = { state: "available", yaml: "" };
		const comparison: ManifestLiveComparison = { clusterContext: "c", object: { apiVersion: "v1", kind: "Service", name: "a" }, origin: { path: "a.yaml" }, local: part, admission: part, live: part, fields: [] };
		expect(comparisonVerdict(comparison)).toBe("The three versions have the same fields.");
		for (const state of ["notFound", "denied", "refused", "withheld", "unavailable"] as const) {
			for (const key of ["admission", "live"] as const) expect(comparisonVerdict({ ...comparison, [key]: { state, reason: "r" } })).toContain("does not show that they match");
		}
		expect(partValue({ state: "denied", reason: "r" }, undefined)).toBe("Unknown");
		expect(partValue(part, undefined)).toBe("Not set");
	});

	test("a Plan needs a complete preview of the current draft", () => {
		const with_ = (change: Partial<ManifestProjectInspection>) => planBlocker({ ...inspection, ...change }, false);
		expect(with_({})).toBeNull();
		expect(planBlocker(inspection, true)).toBe("Preview the draft first.");
		expect(with_({ complete: false })).toBe("Some objects are missing from this preview.");
		expect(with_({ diagnostics: [{ severity: "error", code: "yamlError", message: "m" }] })).toContain("Fix the errors");
		expect(with_({ diagnostics: [{ severity: "warning", code: "serverOwnedField", message: "m" }] })).toBeNull();
		expect(with_({ objects: [] })).toBe("This entry has no objects.");
	});

	test("a Secret on both sides is not compared, and says why", () => {
		const overlay = (name: string) => ({ type: "entry" as const, entry: { kind: "kustomize" as const, path: `overlays/${name}` } });
		const { objects } = compareManifestEntriesMock({ files, left: overlay("staging"), right: overlay("production") });
		const secret = objects.find(({ object }) => object.kind === "Secret");
		expect(secret?.change).toBe("notCompared");
		expect(secret?.reason).toContain("cannot tell");
	});

	test("entries and values files are never offered against each other", () => {
		const entries = compareChoices(inspection);
		expect(entries?.options.map(({ source }) => source.type)).toEqual(["entry", "entry", "entry"]);
		const chart = compareChoices(inspectManifestProjectMock({ files, entry: { kind: "helmChart", path: "charts/checkout" } }));
		expect(chart?.left.key).toBe("charts/checkout/values.yaml");
		expect(chart?.options.map(({ key }) => key)).toEqual(["charts/checkout/values-shared.yaml"]);
	});
});
