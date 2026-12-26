import { describe, expect, test } from "bun:test";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { parse } from "yaml";
import type { PlanItemOutcomeState, PlanRun } from "../../src/lib/plans-types";
import { kindConfig } from "./cluster";
import { ownerLabel } from "./lab-owner";
import { distroless, manifestFile, podObject, workloadObject } from "./nodes-fixtures";
import { labProfile, nodesSpecs, nodesWorkers } from "./nodes-lab";
import { assertHonestRun, evictions } from "./plan-proof";

const owner = "kubecove-e2e-run-1";
const place = { name: "app", namespace: "e2e-app" };

describe("nodes lab", () => {
	test("is chosen by one variable, and never for another command", () => {
		expect(labProfile(undefined, "run", false)).toBe("platform");
		expect(labProfile("nodes", "run", false)).toBe("nodes");
		for (const action of ["dev-up", "cleanup", "fast"]) expect(labProfile("nodes", action, false)).toBe("platform");
		expect(() => labProfile("node", "run", false)).toThrow("platform or nodes");
		expect(() => labProfile("nodes", "run", true)).toThrow("--recovery-lab");
	});
	test("adds workers and leaves the one-node lab as it was", () => {
		const roles = (workers?: number) => parse(kindConfig(workers)).nodes.map(({ role }: { role: string }) => role);
		expect(roles()).toEqual(["control-plane"]);
		expect(roles(nodesWorkers)).toEqual(["control-plane", "worker", "worker"]);
	});
	test("names specs that exist", () => {
		for (const spec of nodesSpecs) expect(existsSync(join(import.meta.dir, "..", spec))).toBe(true);
	});
	test("pins every image it runs", () => {
		const objects = [podObject(place), workloadObject({ ...place, image: distroless })];
		const images = [...JSON.stringify(objects).matchAll(/"image":"([^"]+)"/g)].map(([, image]) => image);
		expect(images).toHaveLength(2);
		for (const image of images) expect(image).toMatch(/@sha256:[a-f0-9]{64}$/);
	});
	test("marks what a picked file contains", () => {
		const { content } = manifestFile("a.yaml", [podObject(place), workloadObject(place)], owner);
		const documents = content.split("\n---\n").map((document) => JSON.parse(document));
		expect(documents.map(({ metadata }) => metadata.labels[ownerLabel])).toEqual([owner, owner]);
	});
});

describe("Plan proof", () => {
	test("counts carried out evictions, not dry runs, refusals or other writes", () => {
		const series = (labels: string, value: number) => `apiserver_request_total{${labels},group="",resource="pods",verb="POST"} ${value}`;
		expect(evictions([
			"# TYPE apiserver_request_total counter",
			series('code="201",dry_run="",subresource="eviction"', 3),
			series('code="201",dry_run="All",subresource="eviction"', 7),
			series('code="429",dry_run="",subresource="eviction"', 11),
			series('code="201",dry_run="",subresource="binding"', 13),
		].join("\n"))).toBe(3);
		expect(evictions("")).toBe(0);
	});
	test("refuses a run that claims more than its items show", () => {
		const target = { apiVersion: "v1", kind: "Pod", ...place };
		const run = (state: PlanRun["state"], ...states: PlanItemOutcomeState[]): PlanRun => ({
			runId: "run", kind: "nodeDrain", clusterContext: "lab", inputDigest: "digest", state, startedAt: "2026-12-24T00:00:00Z",
			items: states.map((outcome, index) => ({ id: String(index), operation: "evict", target, state: outcome })),
		});
		const reviewed = { inputDigest: "digest", items: ["0", "1"].map((id) => ({ id, operation: "evict" as const, target, review: "ready" as const, effect: "", notices: [] })) };
		expect(() => assertHonestRun(run("completed", "applied", "excluded"), reviewed)).not.toThrow();
		expect(() => assertHonestRun(run("partial", "applied", "failed"), reviewed)).not.toThrow();
		expect(() => assertHonestRun(run("running", "applied", "pending"), reviewed)).not.toThrow();
		expect(() => assertHonestRun(run("completed", "applied", "unconfirmed"), reviewed)).toThrow("claims completion");
		expect(() => assertHonestRun(run("stopped", "applied", "running"), reviewed)).toThrow("open items");
		expect(() => assertHonestRun(run("completed", "applied"), reviewed)).toThrow("reviewed items");
		expect(() => assertHonestRun({ ...run("completed", "applied", "applied"), inputDigest: "other" }, reviewed)).toThrow("another input");
	});
});
