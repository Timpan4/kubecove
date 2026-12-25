import { describe, expect, test } from "bun:test";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { parse } from "yaml";
import { kindConfig } from "./cluster";
import { distroless, podObject } from "./nodes-fixtures";
import { labProfile, nodesSpecs, nodesWorkers } from "./nodes-lab";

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
		const objects = [podObject(place), podObject({ ...place, image: distroless })];
		const images = [...JSON.stringify(objects).matchAll(/"image":"([^"]+)"/g)].map(([, image]) => image);
		expect(images).toHaveLength(2);
		for (const image of images) expect(image).toMatch(/@sha256:[a-f0-9]{64}$/);
	});
});
