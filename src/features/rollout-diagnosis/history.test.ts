import { beforeEach, describe, expect, test } from "bun:test";
import type { RolloutDiagnosis, RolloutObserved } from "@/lib/rollout-types";
import type { ResourceSummary } from "@/lib/types";
import {
	droppedText, entryText, entryTimes, MAX_ENTRIES, MAX_OBJECTS, MAX_SILENCE_MS, ObservedHistory, readTicket,
	type HistoryEntry,
} from "./history";

function seen(kind: string, uid: string, facts: Partial<Record<"readiness" | "restarts" | "owner", string>>, recordedAt?: string): RolloutObserved {
	return {
		object: { cluster: "dev", apiVersion: "v1", kind, namespace: "shop", name: kind === "Pod" ? "api-0" : "api", uid },
		facts: (["readiness", "restarts", "owner"] as const).flatMap((field) => {
			const value = facts[field];
			return value === undefined ? [] : [{ field, value, recordedAt }];
		}),
	};
}

function diagnosis(observed: RolloutObserved[], extra: Partial<RolloutDiagnosis> = {}): RolloutDiagnosis {
	return {
		cluster: "dev", namespace: "shop", state: "stuck", summary: "",
		health: { state: "degraded", completeness: "complete", winningSources: [], reasons: [], evidence: [] },
		deployment: null, replicas: null, conditions: [], newRevision: null, lastAvailable: null,
		failures: [], events: [], gaps: [], next: [], observed, unobservedPods: 0, ...extra,
	};
}

const DEPLOYMENT = seen("Deployment", "dep", { readiness: "0 of 1 ready" });
const row = (uid: string): ResourceSummary => ({ cluster: "dev", kind: "Pod", namespace: "shop", name: "api-0", uid, health: "unknown", age: "" });

let history: ObservedHistory;
let now: number;
beforeEach(() => {
	history = new ObservedHistory();
	history.setScope("dev/shop");
	now = 1_000_000;
});

function read(observed: RolloutObserved[], extra?: Partial<RolloutDiagnosis>) {
	now += 15_000;
	return history.observe({ ticket: readTicket(), diagnosis: diagnosis(observed, extra) }, now);
}
const changes = (uid: string) => history.view(row(uid))?.groups.find((group) => group.object.uid === uid)?.entries ?? [];
const texts = (entries: HistoryEntry[]) => entries.map(entryText);

describe("observed history", () => {
	test("keeps the observed time apart from the time Kubernetes recorded", () => {
		read([seen("Pod", "a", { restarts: "1" }, "2026-12-01T09:00:00Z")]);
		expect(history.view(row("a"))).toBeNull();
		read([seen("Pod", "a", { restarts: "2" }, "2026-12-01T09:05:00Z")]);
		const [entry] = changes("a");
		expect(entryText(entry)).toBe("Restarts changed from 1 to 2");
		expect(entryTimes(entry, String)).toEqual([`KubeCove observed ${now}`, "Kubernetes recorded 2026-12-01T09:05:00Z"]);
	});

	test("reports a change once, so the summary beside it is read again only then", () => {
		expect(read([seen("Pod", "a", { restarts: "7" })])).toBe(false);
		expect(read([seen("Pod", "a", { restarts: "7" })])).toBe(false);
		expect(read([seen("Pod", "a", { restarts: "8" })])).toBe(true);
		expect(read([seen("Pod", "a", { restarts: "8" })])).toBe(false);
	});

	test("a difference after a reconnect is not a watched change, and the gap closes only with a later read", () => {
		read([seen("Pod", "a", { restarts: "1" })]);
		const before = now;
		history.watch(row("a"), "connected", now);
		history.watch(row("a"), "lost", now + 1);
		// This read started while disconnected, so its reply cannot end the gap.
		const early = readTicket();
		history.watch(row("a"), "connected", now + 2);
		now += 15_000;
		history.observe({ ticket: early, diagnosis: diagnosis([seen("Pod", "a", { restarts: "2" })]) }, now);
		expect(history.view(row("a"))?.watching[0]).toMatchObject({ kind: "gap", to: null });
		read([seen("Pod", "a", { restarts: "3" })]);
		expect(changes("a").map((entry) => entry.kind === "change" && entry.unwatchedSince)).toEqual([now - 15_000, before]);
		expect(history.view(row("a"))?.watching[0]).toMatchObject({ kind: "gap", from: before + 1, to: now });
		read([seen("Pod", "a", { restarts: "4" })]);
		expect(changes("a")[0]).toMatchObject({ from: "3", to: "4", unwatchedSince: null });
	});

	test("a reconnect without a difference still leaves the gap", () => {
		read([seen("Pod", "a", { restarts: "1" })]);
		history.watch(row("a"), "lost", now);
		history.watch(row("a"), "connected", now);
		read([seen("Pod", "a", { restarts: "1" })]);
		expect(texts(history.view(row("a"))?.watching ?? [])).toEqual(["Was not watching. Live updates were lost."]);
	});

	test("failed reads and long silence are gaps", () => {
		read([seen("Pod", "a", { restarts: "1" })]);
		history.failed(row("other"), "not this one", now + 1);
		history.failed(row("a"), "timeout", now + 1);
		read([seen("Pod", "a", { restarts: "1" })]);
		now += MAX_SILENCE_MS;
		read([seen("Pod", "a", { restarts: "2" })]);
		expect(texts(history.view(row("a"))?.watching ?? [])).toEqual([
			"Was not watching. KubeCove was not reading these objects.",
			"Was not watching. Rollout evidence could not be read: timeout",
		]);
		expect(changes("a")[0]).toMatchObject({ kind: "change", unwatchedSince: now - 15_000 - MAX_SILENCE_MS });
	});

	test("silence of a watched Pod without a rollout is no gap until its view reopens", () => {
		const quiet = { state: "notApplicable" as const };
		read([seen("Pod", "a", { restarts: "1" })], quiet);
		now += MAX_SILENCE_MS;
		read([seen("Pod", "a", { restarts: "2" })], quiet);
		expect(history.view(row("a"))?.watching).toEqual([]);
		history.open();
		now += MAX_SILENCE_MS;
		read([seen("Pod", "a", { restarts: "2" })], quiet);
		expect(history.view(row("a"))?.watching).toHaveLength(1);
	});

	test("an object missing from a read was not watched in between", () => {
		read([DEPLOYMENT, seen("Pod", "a", { restarts: "1" })]);
		const last = now;
		read([DEPLOYMENT], { state: "healthy" });
		read([DEPLOYMENT, seen("Pod", "a", { restarts: "2" })]);
		expect(changes("a")[0]).toMatchObject({ kind: "change", unwatchedSince: last });
	});

	test("a recreated Pod with the same name starts its own history", () => {
		read([DEPLOYMENT, seen("Pod", "a", { restarts: "7" })]);
		read([DEPLOYMENT, seen("Pod", "a", { restarts: "8" })]);
		read([DEPLOYMENT, seen("Pod", "b", { restarts: "0" })]);
		expect(texts(changes("a"))).toEqual(["Restarts changed from 7 to 8"]);
		expect(texts(changes("b"))).toEqual(["First observed"]);
		expect(history.view(row("b"))?.groups.map((group) => [group.object.uid, group.current])).toEqual([["b", true], ["a", false]]);
	});

	test("another investigation drops the last one", () => {
		read([DEPLOYMENT, seen("Pod", "a", { restarts: "1" })]);
		read([DEPLOYMENT, seen("Pod", "a", { restarts: "2" })]);
		read([seen("Pod", "elsewhere", { restarts: "0" })]);
		expect(history.view(row("a"))).toBeNull();
		expect(history.view(row("elsewhere"))).toBeNull();
	});

	test("a scope change clears the history and refuses a late reply", () => {
		read([seen("Pod", "a", { restarts: "1" })]);
		read([seen("Pod", "a", { restarts: "2" })]);
		const late = readTicket();
		history.setScope("prod/shop");
		history.observe({ ticket: late, diagnosis: diagnosis([seen("Pod", "a", { restarts: "3" })]) }, now);
		read([seen("Pod", "a", { restarts: "4" })]);
		expect(history.view(row("a"))).toBeNull();
		read([seen("Pod", "a", { restarts: "5" })]);
		expect(texts(changes("a"))).toEqual(["Restarts changed from 4 to 5"]);
	});

	test.each(["a", "b"])("scope changes discard the watch for Pod %s, active or pending", (uid) => {
		read([seen("Pod", "a", { restarts: "1" })]);
		history.watch(row(uid), "unavailable", now, "forbidden");
		history.setScope("dev/all");
		read([seen("Pod", "c", { restarts: "0" })]);
		expect(history.view(row("c"))).toBeNull();
	});

	test("an older reply never overwrites a newer one", () => {
		read([seen("Pod", "a", { readiness: "Not ready" })]);
		const slow = readTicket();
		read([seen("Pod", "a", { readiness: "Ready" })]);
		history.observe({ ticket: slow, diagnosis: diagnosis([seen("Pod", "a", { readiness: "Not ready" })]) }, now + 1);
		expect(texts(changes("a"))).toEqual(["Readiness changed from Not ready to Ready"]);
	});

	test("dropped entries are counted, not hidden", () => {
		for (let count = 0; count <= MAX_ENTRIES + 3; count += 1) read([seen("Pod", "a", { restarts: String(count) })]);
		const view = history.view(row("a"));
		expect(view?.total).toBe(MAX_ENTRIES);
		expect(view?.dropped).toMatchObject({ entries: 3, objects: 0 });
		expect(view?.dropped && droppedText(view.dropped)).toBe("Dropped 3 older entries to stay within the limit. Earlier history is incomplete.");
	});

	test("the number of followed objects is bounded and never drops one the read lists", () => {
		read([DEPLOYMENT]);
		for (let index = 0; index < MAX_OBJECTS + 1; index += 1) read([DEPLOYMENT, seen("Pod", `p${index}`, { restarts: "0" })]);
		expect(history.view(row("p0"))).toBeNull();
		expect(history.view(row("p1"))).toBeNull();
		const view = history.view(row("dep"));
		expect(view?.groups).toHaveLength(MAX_OBJECTS - 1);
		expect(view?.dropped).toMatchObject({ entries: 2, objects: 2 });
	});

	test("an unavailable source is recorded once, and a settled read does not claim it came back", () => {
		const gaps = [{ kind: "Event", status: "denied" as const, message: "Permission denied to list Events in shop." }];
		read([DEPLOYMENT], { gaps });
		read([DEPLOYMENT], { gaps });
		read([DEPLOYMENT], { state: "healthy" });
		const sources = () => texts(history.view(row("dep"))?.watching ?? []);
		expect(sources()).toEqual(["Permission denied to list Events in shop."]);
		read([DEPLOYMENT]);
		expect(sources()[0]).toBe("Event evidence can be read again.");
	});

	test("a source that a read skipped is not reported as readable again", () => {
		const evidence = { source: "status" as const, object: DEPLOYMENT.object, path: "" };
		const replicas = { desired: 1, total: 1, updated: 1, ready: 0, available: 0, affected: 0, evidence };
		const newRevision = { object: DEPLOYMENT.object, revision: 2, createdAt: null, desired: 1, ready: 0, available: 0, images: [], evidence: [] };
		const denied = (kind: string) => ({ kind, status: "denied" as const, message: `Permission denied to list ${kind}s in shop.` });
		const sources = () => texts(history.view(row("dep"))?.watching ?? []);
		read([DEPLOYMENT], { replicas, newRevision, gaps: [denied("Pod"), denied("ReplicaSet")] });
		const before = sources();
		expect(before).toHaveLength(2);
		// The Deployment could not be read, so neither list was tried.
		read([DEPLOYMENT], { gaps: [] });
		expect(sources()).toEqual(before);
		// ReplicaSets were listed, but the new one is not known, so Pods were not.
		read([DEPLOYMENT], { replicas });
		expect(sources()).toEqual(["ReplicaSet evidence can be read again.", ...before]);
		read([DEPLOYMENT], { replicas, newRevision });
		expect(sources()[0]).toBe("Pod evidence can be read again.");
	});

	test("live updates are available again only once the watch connects", () => {
		const sources = () => texts((history.view(row("dep"))?.watching ?? []).filter((entry) => entry.kind === "source"));
		read([DEPLOYMENT]);
		history.watch(row("dep"), "unavailable", now, "forbidden");
		read([DEPLOYMENT]);
		const unavailable = ["Live updates are unavailable: forbidden"];
		for (const state of ["lost", "opening"] as const) {
			history.watch(row("dep"), state, now);
			read([DEPLOYMENT]);
			expect(sources()).toEqual(unavailable);
		}
		history.watch(row("dep"), "connected", now);
		read([DEPLOYMENT]);
		expect(sources()).toEqual(["Live updates are available again.", ...unavailable]);
	});

	test("a watch that is already lost at the first read leaves a gap", () => {
		history.watch(row("a"), "lost", now);
		read([seen("Pod", "a", { restarts: "1" })]);
		const first = now;
		expect(history.view(row("a"))?.watching).toMatchObject([{ kind: "gap", from: first, to: null }]);
		history.watch(row("a"), "connected", now);
		read([seen("Pod", "a", { restarts: "2" })]);
		expect(changes("a")[0]).toMatchObject({ from: "1", to: "2", unwatchedSince: first });
		expect(history.view(row("a"))?.watching).toMatchObject([{ kind: "gap", from: first, to: now }]);
	});

	test("a watch that becomes unavailable is recorded without another read", () => {
		const watching = () => texts(history.view(row("a"))?.watching ?? []);
		const unavailable = "Live updates are unavailable: forbidden";
		read([seen("Pod", "a", { restarts: "1" })], { state: "notApplicable" });
		history.watch(row("a"), "unavailable", now, "forbidden");
		history.watch(row("a"), "unavailable", now, "forbidden");
		expect(watching()).toEqual([unavailable]);
		read([seen("Pod", "a", { restarts: "1" })], { state: "notApplicable" });
		expect(watching()).toEqual([unavailable]);

		// A failure from before the first read is recorded with that read.
		history.setScope("other");
		history.watch(row("a"), "unavailable", now, "forbidden");
		expect(watching()).toEqual([]);
		read([seen("Pod", "a", { restarts: "1" })], { state: "notApplicable" });
		expect(watching()).toEqual([unavailable]);
	});

	test("the watch of an unrelated resource leaves no trace in the followed investigation", () => {
		const quiet = { state: "notApplicable" as const };
		read([seen("Pod", "a", { restarts: "1" })], quiet);
		history.watch(row("a"), "connected", now);
		for (const state of ["opening", "unavailable", "lost", "connected"] as const) history.watch(row("b"), state, now, "forbidden");
		// No diagnosis of the other Pod arrived before the first one is opened again.
		history.watch(row("a"), "connected", now);
		read([seen("Pod", "a", { restarts: "2" })], quiet);
		expect(history.view(row("a"))?.watching).toEqual([]);
		expect(changes("a")[0]).toMatchObject({ kind: "change", unwatchedSince: null });

		// Its first read starts another investigation with only the present state of its watch.
		history.watch(row("b"), "lost", now);
		history.watch(row("b"), "unavailable", now, "forbidden");
		read([seen("Pod", "b", { restarts: "0" })], quiet);
		expect(texts(history.view(row("b"))?.watching ?? [])).toEqual(["Live updates are unavailable: forbidden"]);
	});

	test("an outage before the first diagnosis is kept when the resource belongs to the investigation", () => {
		read([DEPLOYMENT]);
		history.watch(row("dep"), "connected", now);
		const lost = now + 1;
		history.watch(row("b"), "opening", now);
		history.watch(row("b"), "unavailable", now, "forbidden");
		for (let count = 0; count < 5; count += 1) {
			history.watch(row("b"), "lost", lost + count);
			history.watch(row("b"), "connected", lost + count);
		}
		expect(history.view(row("dep"))).toBeNull();
		read([DEPLOYMENT, seen("Pod", "b", { restarts: "0" })]);
		const watching = history.view(row("b"))?.watching ?? [];
		expect(texts(watching)).toEqual([
			"Live updates are available again.",
			"Was not watching. Live updates were lost.",
			"Live updates are unavailable: forbidden",
		]);
		expect(watching[1]).toMatchObject({ from: lost, to: now });
	});

	test("a finished rollout proves that its Deployment can be read again", () => {
		const denied = (kind: string) => ({ kind, status: "denied" as const, message: `Permission denied for ${kind}.` });
		const pod = seen("Pod", "a", { restarts: "1" });
		const sources = () => texts(history.view(row("a"))?.watching ?? []);
		read([pod], { state: "unknown", gaps: [denied("Deployment"), denied("Event")] });
		read([DEPLOYMENT, pod], { state: "healthy" });
		const recovered = ["Deployment evidence can be read again.", "Permission denied for Event.", "Permission denied for Deployment."];
		expect(sources()).toEqual(recovered);
		read([pod], { state: "unknown", gaps: [denied("Deployment"), denied("Event")] });
		expect(sources()[0]).toBe("Permission denied for Deployment.");
		expect(sources()).toHaveLength(4);
	});

	test("an open gap outlasts the entry limit and still closes", () => {
		read([seen("Pod", "a", { restarts: "0" })]);
		history.watch(row("a"), "lost", now);
		for (let count = 1; count <= MAX_ENTRIES + 3; count += 1) read([seen("Pod", "a", { restarts: String(count) })]);
		const view = () => history.view(row("a"));
		expect(view()?.watching).toMatchObject([{ kind: "gap", to: null }]);
		expect(view()).toMatchObject({ total: MAX_ENTRIES, dropped: { entries: 4 } });
		history.watch(row("a"), "connected", now);
		read([seen("Pod", "a", { restarts: String(MAX_ENTRIES + 3) })]);
		expect(view()?.watching).toMatchObject([{ kind: "gap", to: now }]);
	});
});
