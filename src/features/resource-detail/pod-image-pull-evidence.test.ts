import { describe, expect, test } from "bun:test";
import { imagePullEvidence } from "./pod-image-pull-evidence";

// Failure modes, written before the helper's tests:
// non-Pod kind, missing or malformed status lists, non-object entries, pull reason only
// in lastState, other waiting reasons, empty or missing message and image, init/regular
// ordering, previous state present or absent, non-numeric exit code.

const pulling = {
	name: "api",
	image: "registry.example.test/api:v2.4.1",
	ready: false,
	restartCount: 0,
	state: { waiting: { reason: "ImagePullBackOff", message: "Back-off pulling image \"registry.example.test/api:v2.4.1\"" } },
	lastState: { terminated: { reason: "Error", exitCode: 1 } },
};

describe("imagePullEvidence", () => {
	test("returns nothing for a non-Pod kind or missing status", () => {
		expect(imagePullEvidence({ containerStatuses: [pulling] }, "Deployment")).toEqual([]);
		expect(imagePullEvidence(undefined, "Pod")).toEqual([]);
	});

	test("reads the current pull failure with its exact container and image", () => {
		expect(imagePullEvidence({ containerStatuses: [pulling] }, "Pod")).toEqual([
			{
				container: "api",
				containerType: "container",
				image: "registry.example.test/api:v2.4.1",
				reason: "ImagePullBackOff",
				message: "Back-off pulling image \"registry.example.test/api:v2.4.1\"",
				previousState: "terminated - Error (exit 1)",
			},
		]);
	});

	test("ignores a pull reason that appears only in lastState", () => {
		const status = {
			containerStatuses: [{ ...pulling, state: { running: { startedAt: "2026-12-16T10:00:00Z" } }, lastState: pulling.state }],
		};
		expect(imagePullEvidence(status, "Pod")).toEqual([]);
	});

	test("excludes other waiting reasons", () => {
		const status = {
			containerStatuses: [{ ...pulling, state: { waiting: { reason: "CrashLoopBackOff" } } }],
		};
		expect(imagePullEvidence(status, "Pod")).toEqual([]);
	});

	test("reports missing message and image as absent instead of guessing", () => {
		const status = {
			containerStatuses: [{ name: "api", state: { waiting: { reason: "ErrImagePull", message: "" } } }],
		};
		const [item] = imagePullEvidence(status, "Pod");
		expect(item.message).toBeUndefined();
		expect(item.image).toBeUndefined();
		expect(item.previousState).toBeUndefined();
	});

	test("lists init, regular and ephemeral containers in that order", () => {
		const status = {
			initContainerStatuses: [{ name: "migrate", image: "db:1", state: { waiting: { reason: "ErrImagePull" } } }],
			containerStatuses: [{ name: "api", image: "api:2", state: { waiting: { reason: "ImagePullBackOff" } } }],
			ephemeralContainerStatuses: [{ name: "debug", image: "debug:3", state: { waiting: { reason: "ErrImagePull" } } }],
		};
		expect(imagePullEvidence(status, "Pod").map((item) => `${item.containerType}:${item.container}`)).toEqual([
			"init:migrate",
			"container:api",
			"ephemeral:debug",
		]);
	});

	test("skips malformed list entries and non-array lists", () => {
		const status = {
			containerStatuses: ["bad", null, { name: "api", image: "api:2", state: { waiting: { reason: "ErrImagePull" } } }],
			initContainerStatuses: "not-a-list",
		};
		expect(imagePullEvidence(status, "Pod").map((item) => item.container)).toEqual(["api"]);
	});

	test("drops a non-numeric exit code from the previous state", () => {
		const status = {
			containerStatuses: [{ ...pulling, lastState: { terminated: { reason: "Error", exitCode: "1" } } }],
		};
		expect(imagePullEvidence(status, "Pod")[0].previousState).toBe("terminated - Error");
	});
});
