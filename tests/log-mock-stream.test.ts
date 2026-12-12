import { expect, jest, test } from "bun:test";
import { createDevMockTauriClient } from "../src/lib/tauri-dev-mocks";
import { createStreamChannel, startPodLogStream, stopStream } from "../src/lib/tauri-streams";
import type { StreamMessage } from "../src/lib/types";

test("stopping a mock log stream suppresses queued messages only for that stream", async () => {
	const client = createDevMockTauriClient({ latencyMs: 0 });
	const request = { clusterContext: "mock-dev", namespace: "payments", podName: "api", previous: true };
	const received: StreamMessage[] = [];
	const channel = () => createStreamChannel((message) => received.push(message), client);
	jest.useFakeTimers();
	try {
		const first = await startPodLogStream(client, request, channel());
		const second = await startPodLogStream(client, request, channel());
		expect(await stopStream(client, first)).toBe(true);
		jest.runOnlyPendingTimers();
		expect(await stopStream(client, second)).toBe(true);
		expect(received.map((message) => message.type)).toEqual(["started", "status", "logLines", "logLines", "stopped"]);
		expect(received.every((message) => message.streamId === second)).toBe(true);
	} finally {
		jest.useRealTimers();
	}
});
