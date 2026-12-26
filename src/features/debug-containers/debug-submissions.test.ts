import { expect, test } from "bun:test";
import { QueryClient } from "@tanstack/svelte-query";
import { get } from "svelte/store";
import type { DebugContainerResult } from "@/lib/debug-containers-types";
import { sessionEnded } from "@/lib/session-end";
import { getDebugSubmissions } from "./debug-submissions";

// Failure mode: the next person in this browser finds a request of the previous one.
test("a debug request ends with its session", () => {
	const client = new QueryClient();
	const answer: DebugContainerResult = {
		target: { clusterContext: "mock-dev", namespace: "payments", podName: "api-0", podUid: "uid-1" },
		container: "debug-1", submission: "accepted", message: "Added", submittedAt: "2026-12-25T10:00:00Z",
	};
	const before = getDebugSubmissions(client);
	before.record("pod", answer);
	expect(get(getDebugSubmissions(client)).size).toBe(1);
	sessionEnded();
	// An answer that arrives now belongs to the ended session.
	before.record("other", answer);
	expect(get(getDebugSubmissions(client)).size).toBe(0);
});
