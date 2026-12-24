import { expect, test } from "bun:test";
import { FOLLOW_ALL, logPodCounts, logSourceIdentity, logSourceLabel, logSourceNotices, logSourceSuffix, selectsNoLogSource, setLogFollow, toggleLogContainer } from "../src/features/resource-detail/log-sources";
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

test("a restarted container is a stream of its own", () => {
	const line = { podName: "api-0", podUid: "0a1b2c3d-0000", container: "api", restart: 2 };
	const target = { kind: "StatefulSet", cluster: "dev", namespace: "shop", name: "api", age: "1m", health: "healthy" } as const;
	expect(logSourceLabel(line, new Set())).toBe("api-0/api#2");
	expect(logSourceLabel({ ...line, restart: 0 }, new Set())).toBe("api-0/api");
	expect(logSourceIdentity(target, line)).toBe("dev / shop / api-0 / api · Pod UID 0a1b2c3d-0000 · Restart 2");
});

test("gaps, joins and clocks are dated, and an unverified Pod is not called joined", () => {
	const current = report(
		{ ...source("api-0", "a", "api", "streaming"), joined: true, joinedAt: "10:00:09", gap: true, gapAt: "10:00:30", restart: 1, clockOffset: 1200 },
		{ ...source("api-1", "b", "api", "unverified"), joined: true, joinedAt: "10:00:10" },
		{ ...source("api-2", "c", "api", "notFollowed"), joined: true, joinedAt: "10:00:11" },
	);
	expect(logSourceNotices(current, false, 1100, undefined, 1000)).toEqual({
		problems: "Lines may be missing: api-0/api at 10:00:30. New Pods not followed: api-2. Owner not verified, so not read: api-1. Line times differ from arrival: api-0/api 1,200 s ahead.",
		notes: "Joined: api-0 at 10:00:09. Only the newest 1,000 lines per container are searched, so this period can have more. 1,100 lines dropped while paused.",
	});
});
