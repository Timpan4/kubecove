import { writeFile } from "node:fs/promises";
import { join } from "node:path";
import { browser, expect } from "@wdio/globals";
import { describe, it } from "mocha";

describe("resource detail watch refresh", () => {
	it("reads details again before it reports that the opened object was replaced", async () => {
		await browser.url("/");
		const open = (liveUid: string) => browser.execute(async (uid) => {
			const fixture = "/e2e/fixtures/resource-detail-watch-regression.ts";
			return (await import(/* @vite-ignore */ fixture)).resourceDetailCachedUidRegression(uid);
		}, liveUid);
		expect(await open("opened-uid")).toEqual({ cached: null, read: null, detailReads: 1 });
		expect(await open("another-uid")).toEqual({ cached: null, read: "Opened UID opened-uid, live UID another-uid", detailReads: 1 });
	});
	it("traces the opened Flux object, not the cached or the live one", async () => {
		await browser.url("/");
		const result = await browser.execute(async () => {
			const fixture = "/e2e/fixtures/resource-detail-watch-regression.ts";
			return (await import(/* @vite-ignore */ fixture)).resourceDetailCachedUidRegression("another-uid", true);
		});
		expect(result.tracedUids.length).toBeGreaterThan(0);
		expect(new Set(result.tracedUids)).toEqual(new Set(["opened-uid"]));
	});
	it("retries a failed reconnect read without another watch event", async () => {
		await browser.url("/");
		const result = await browser.execute(async () => {
			const fixture = "/e2e/fixtures/resource-detail-watch-regression.ts";
			return (await import(/* @vite-ignore */ fixture)).resourceDetailWatchRegression(false, true, true);
		});
		expect(result).toEqual({ detailReads: 3, eventReads: 2, details: "new", events: [] });
		const artifacts = process.env.KUBECOVE_E2E_ARTIFACTS;
		if (!artifacts) throw new Error("Artifact directory is required");
		await writeFile(join(artifacts, "resource-detail-failed-reconnect.json"), JSON.stringify(result, null, 2));
	});
	it("catches up after resource and event watches reconnect", async () => {
		await browser.url("/");
		const result = await browser.execute(async () => {
			const fixture = "/e2e/fixtures/resource-detail-watch-regression.ts";
			return (await import(/* @vite-ignore */ fixture)).resourceDetailWatchRegression(false, true);
		});
		expect(result).toEqual({ detailReads: 2, eventReads: 2, details: "new", events: [] });
		const artifacts = process.env.KUBECOVE_E2E_ARTIFACTS;
		if (!artifacts) throw new Error("Artifact directory is required");
		await writeFile(join(artifacts, "resource-detail-reconnect.json"), JSON.stringify(result, null, 2));
	});
	it("reads again after a watch joins a pre-change details or events read", async () => {
		await browser.url("/");
		const result = await browser.execute(async () => {
			const fixture = "/e2e/fixtures/resource-detail-watch-regression.ts";
			const { resourceDetailWatchRegression } = await import(/* @vite-ignore */ fixture);
			return resourceDetailWatchRegression();
		});
		expect(result).toEqual({ detailReads: 2, eventReads: 2, details: "new", events: [] });
		const artifacts = process.env.KUBECOVE_E2E_ARTIFACTS;
		if (!artifacts) throw new Error("Artifact directory is required");
		await writeFile(join(artifacts, "resource-detail-watch.json"), JSON.stringify(result, null, 2));
	});
	it("does not repeat details refreshes for a disabled fetching Argo inspector", async () => {
		await browser.url("/");
		const result = await browser.execute(async () => {
			const fixture = "/e2e/fixtures/resource-detail-watch-regression.ts";
			const { resourceDetailWatchRegression } = await import(/* @vite-ignore */ fixture);
			return resourceDetailWatchRegression(true);
		});
		expect(result).toEqual({ detailReads: 2, eventReads: 2, details: "new", events: [] });
		const artifacts = process.env.KUBECOVE_E2E_ARTIFACTS;
		if (!artifacts) throw new Error("Artifact directory is required");
		await writeFile(join(artifacts, "resource-detail-disabled-argo-watch.json"), JSON.stringify(result, null, 2));
	});
});
