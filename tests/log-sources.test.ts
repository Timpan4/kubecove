import { expect, test } from "bun:test";
import { FOLLOW_ALL, logPodCounts, logSourceLabel, logSourceSuffix, selectsNoLogSource, setLogFollow, toggleLogContainer } from "../src/features/resource-detail/log-sources";
import type { LogSourceState, LogSourcesMessage } from "../src/lib/types";

const source = (podName: string, podUid: string, container: string, status: LogSourceState["status"]): LogSourceState => ({ podName, podUid, container, status });
const report = (...sources: LogSourceState[]): LogSourcesMessage => ({ type: "logSources", streamId: "s", sources, unlisted: 0, limit: 50 });

test("Pods are counted once, and a selection without them reads nothing", () => {
	const current = report(
		source("api-0", "old", "api", "left"),
		source("api-0", "new", "api", "streaming"),
		source("api-0", "new", "proxy", "waiting"),
		source("api-1", "one", "api", "streaming"),
	);
	expect(logPodCounts(current, FOLLOW_ALL)).toEqual({ selected: 2, total: 2 });
	expect(selectsNoLogSource(current, FOLLOW_ALL)).toBe(false);
	const noApi = toggleLogContainer(FOLLOW_ALL, "api");
	expect(logPodCounts(current, noApi)).toEqual({ selected: 1, total: 2 });
	expect(selectsNoLogSource(current, noApi)).toBe(false);
	const none = toggleLogContainer(noApi, "proxy");
	expect(logPodCounts(current, none)).toEqual({ selected: 0, total: 2 });
	expect(selectsNoLogSource(current, none)).toBe(true);
});

test("without current Pods only a fixed selection can read nothing", () => {
	const gone = report(source("api-0", "old", "api", "left"));
	expect(selectsNoLogSource(gone, FOLLOW_ALL)).toBe(false);
	expect(selectsNoLogSource(gone, setLogFollow(FOLLOW_ALL, gone.sources, false))).toBe(true);
	expect(selectsNoLogSource(report(), FOLLOW_ALL)).toBe(false);
	expect(selectsNoLogSource(null, FOLLOW_ALL)).toBe(false);
});

test("the UID and container stay apart from the Pod name", () => {
	const line = { podName: "api-0", podUid: "0a1b2c3d-0000", container: "api" };
	expect(logSourceSuffix(line, new Set())).toBe("/api");
	expect(logSourceSuffix(line, new Set(["api-0"]))).toBe(" (0a1b2c3d)/api");
	expect(logSourceLabel(line, new Set(["api-0"]))).toBe("api-0 (0a1b2c3d)/api");
});
