import { describe, expect, test } from "bun:test";
import type { FleetApiReport, FleetContextReport } from "@/lib/fleet-types";
import { configureFleet, fleetApiMock, fleetContextMock } from "@/lib/tauri-dev-mock-fleet";
import { apiFacts, apiSummary, certificateNotes, certificateRows, contextFacts, evidenceNote, findingNotes, fleetGroups, fleetHeadline, type FleetContextRead, rowLabel, tableNote } from "./fleet-model";
import { fleetObjectResource } from "./fleet-objects";

const read = (report: FleetContextReport, refreshing = false): FleetContextRead => ({ context: report.cluster, state: "read", report, refreshing, readingTlsSecrets: false });
const facts = (report: FleetContextReport) => Object.fromEntries(contextFacts(report, {}, false).map(({ label, value }) => [label, value]));

describe("fleet page texts", () => {
	test("a read that is missing never shows as zero", () => {
		const report = fleetContextMock("mock-dev", false);
		const { nodes: _nodes, version: _version, ...rest } = report;
		const unread = { ...rest, workloads: { available: 0, unavailable: 0, scaledToZero: 0, unknown: 0 }, coverage: [{ area: "workloads" as const, state: "unavailable" as const }] };
		expect(facts(unread)).toEqual({
			Kubernetes: "Not read", Workloads: "Not read", Nodes: "Not read", "CPU requests": "Not read", "Memory requests": "Not read", "TLS Secrets": "Not read",
		});
	});

	test("the headline counts only finished reads, and a failed or partial one is incomplete", () => {
		const dev = fleetContextMock("mock-dev", false);
		const failed: FleetContextRead = { context: "b", state: "failed", message: "No answer." };
		expect(fleetHeadline([read(dev), { context: "b", state: "reading" }]).text).toBe("Read 1 of 2 contexts.");
		expect(fleetHeadline([read(dev, true), failed]).text).toBe("Read 0 of 2 contexts.");
		expect(fleetHeadline([read(dev), failed])).toEqual({ complete: false, text: "Incomplete: 1 of 2 contexts could not be read completely." });
		// TLS Secrets that nobody asked for are no gap.
		expect(fleetHeadline([read(dev)])).toEqual({ complete: true, text: "Read 1 context." });
	});

	test("an empty list names the contexts it cannot speak for", () => {
		configureFleet("denied-namespace");
		const denied = fleetContextMock("admin@solid-k8s", false);
		configureFleet("base");
		expect(findingNotes([read(denied), { context: "b", state: "failed", message: "No answer." }, { context: "c", state: "reading" }]))
			.toEqual(["Still reading c.", "Not read completely: admin@solid-k8s, b."]);
		expect(certificateNotes([read(fleetContextMock("docker-desktop", false))]))
			.toEqual(["cert-manager is not installed: docker-desktop.", "TLS Secrets not read: docker-desktop."]);
	});

	test("a certificate row says when it ended, and one without a date says so", () => {
		const report = fleetContextMock("admin@solid-k8s", false);
		const [certificate] = report.certificates;
		const label = (change: Partial<typeof certificate>) => rowLabel(certificateRows([read({ ...report, certificates: [{ ...certificate, ...change }] })])[0]);
		expect(label({ daysLeft: -1 })).toContain("Expired · Ended 1 day ago");
		expect(label({ daysLeft: 0, state: "expired" })).toContain("Expired · Ended today");
		expect(label({ daysLeft: 0, state: "expiring" })).toContain("Expiring · Ends today");
		expect(label({ daysLeft: undefined, notAfter: undefined, state: "unreadable" })).toContain("No readable date · cert-manager");
	});

	test("a label that reads like the group without labels stays its own group", () => {
		expect(fleetGroups(["a", "b"], new Map([["a", { team: "No team" }]]), "team")).toEqual([
			{ key: "label:No team", label: "No team", contexts: ["a"] },
			{ key: "unlabeled", label: "No team", contexts: ["b"] },
		]);
	});
});

describe("fleet API texts", () => {
	test("an incomplete check does not claim that nothing changes", () => {
		const clean = fleetApiMock("admin@solid-k8s");
		const partial: FleetApiReport = { ...clean, coverage: [{ area: "apis", state: "unavailable" }] };
		expect(apiSummary(clean)).toBe("Nothing that Kubernetes 1.34 changes is served or has evidence here.");
		expect(apiSummary(partial)).toBe("Nothing that Kubernetes 1.34 changes was found in what could be read.");
		expect(tableNote({ ...clean, targetVersion: "1.40", tableVersion: "1.38" })).toContain("ends at 1.38");
		expect(tableNote({ ...clean, targetVersion: "1.9", tableVersion: "1.38" })).toBeUndefined();
	});

	test("unread objects and discovery stay unknown", () => {
		const [api] = fleetApiMock("docker-desktop").apis;
		const unread = { ...api, served: "unknown" as const, kindInstalled: undefined, storedObjects: undefined, objectsComplete: false, evidence: [], evidenceObjects: 0 };
		expect(apiFacts(unread, "1.32").slice(2).map(({ value }) => value)).toEqual(["Unknown", "Unknown", "Not read"]);
		expect(evidenceNote(unread)).toBe("No evidence of use was found in what could be read.");
		expect(evidenceNote({ ...api, evidenceObjects: 3 })).toBe("2 more objects with evidence are not listed.");
	});
});

test("an object opens by its exact kind in its own context", () => {
	const at = { cluster: "a", name: "x", uid: "u" };
	expect(fleetObjectResource({ ...at, apiVersion: "apps/v1", kind: "Deployment", namespace: "n" })).toEqual({ cluster: "a", name: "x", uid: "u", apiVersion: "apps/v1", kind: "Deployment", namespace: "n", age: "", health: "unknown" });
	expect(fleetObjectResource({ ...at, apiVersion: "networking.k8s.io/v1", kind: "IngressClass" })).toMatchObject({ plural: "ingressclasses", namespaced: false, dynamic: true });
	expect(fleetObjectResource({ ...at, apiVersion: "scheduling.k8s.io/v1", kind: "PriorityClass" })).toMatchObject({ plural: "priorityclasses", group: "scheduling.k8s.io" });
	expect(fleetObjectResource({ ...at, apiVersion: "storage.k8s.io/v1", kind: "CSIStorageCapacity", namespace: "n" })).toMatchObject({ plural: "csistoragecapacities", namespaced: true });
});
