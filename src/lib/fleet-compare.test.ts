import { describe, expect, test } from "bun:test";
import { compareFleet } from "./fleet-compare";
import { configureFleet, fleetContextMock } from "./tauri-dev-mock-fleet";

const states = (rows: ReturnType<typeof compareFleet>) => Object.fromEntries(rows.map(({ label, state }) => [label, state]));

// `rust/crates/models/src/fleet/compare.rs` has the same cases for GPUI.
describe("fleet comparison", () => {
	test("a denied namespace makes an add-on neither absent nor equal", () => {
		configureFleet("denied-namespace");
		const baseline = fleetContextMock("mock-dev", false);
		const denied = fleetContextMock("admin@solid-k8s", false);
		configureFleet("base");
		expect(states(compareFleet(baseline, denied))).toEqual({
			Kubernetes: "different", Kubelet: "unknown", "cert-manager": "different", CoreDNS: "unknown", "ingress-nginx": "unknown", Traefik: "unknown",
		});
		expect(states(compareFleet(fleetContextMock("mock-dev", false), fleetContextMock("admin@solid-k8s", false)))).toEqual({
			Kubernetes: "different", Kubelet: "different", "cert-manager": "different", Cilium: "onlyContext", CoreDNS: "same", Traefik: "onlyBaseline",
		});
	});

	test("a partial side differs only by a version the complete side lacks", () => {
		const report = fleetContextMock("mock-dev", false);
		const [addOn] = report.addOns;
		const some = (state: "complete" | "partial", versions: string[]) => ({
			...report,
			addOns: versions.map((version) => ({ ...addOn, version })),
			coverage: report.coverage.map((entry) => (entry.area === "workloads" ? { ...entry, state } : entry)),
		});
		const cases = [
			[["2"], ["2", "3"], "complete", "unknown"],
			[["1", "2"], ["2", "3"], "complete", "different"],
			[["2"], ["3"], "partial", "unknown"],
		] as const;
		for (const [partial, other, coverage, expected] of cases) {
			const [left, right] = [some("partial", [...partial]), some(coverage, [...other])];
			expect(states(compareFleet(left, right))["cert-manager"]).toBe(expected);
			expect(states(compareFleet(right, left))["cert-manager"]).toBe(expected);
		}
	});

	test("an add-on that runs two versions differs from one version", () => {
		const baseline = fleetContextMock("mock-dev", false);
		const [certManager] = baseline.addOns;
		const mixed = { ...baseline, addOns: [...baseline.addOns, { ...certManager, version: "v1.17.0" }] };
		expect(compareFleet(baseline, mixed).find(({ label }) => label === "cert-manager")).toEqual({
			topic: "addOn", label: "cert-manager", baseline: "v1.18.2", context: "v1.17.0, v1.18.2", state: "different",
		});
	});
});
