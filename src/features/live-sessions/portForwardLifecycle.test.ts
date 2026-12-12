import { queryKeys } from "@/lib/queryKeys";
import { createMockTauriClient } from "@/lib/tauri";
import type { JsonObject, PortForwardSessionSummary } from "@/lib/types";
import { createWorkspaceRecord } from "@/lib/workspace-model";
import {
	parseSavedPortForwardForWorkspace,
	portForwardQueryOptions,
	portForwardSessionsForWorkspace,
	reconnectPortForward,
	savedPortForwardStartFailureMessage,
	shouldAutoStartSavedPortForwards,
	shouldShowSavedPortForwardRestorePrompt,
	startSavedPortForward,
	startSavedPortForwards,
} from "./portForwardLifecycle";

declare function describe(name: string, fn: () => void): void;
declare function test(name: string, fn: () => void | Promise<void>): void;
declare function expect<T>(actual: T): {
	toBe<Expected>(expected: Expected): void;
	toEqual<Expected>(expected: Expected): void;
};

function session(
	id: string,
	clusterContext: string,
	kubeconfigSourceKey = "kubeconfigSource=default",
): PortForwardSessionSummary {
	return {
		id,
		clusterContext,
		kubeconfigSourceKey,
		namespace: "payments",
		targetKind: "Pod",
		targetName: "api-0",
		podName: "api-0",
		remotePort: 8080,
		resolvedPodName: "api-0",
		resolvedPodPort: 8080,
		localPort: 18080,
		localAddress: "127.0.0.1",
		localUrl: "http://127.0.0.1:18080",
		status: "listening",
		startedAt: "2026-07-10T00:00:00Z",
	};
}

describe("port forward lifecycle", () => {
	test("owns sorted polling query options", async () => {
		const client = createMockTauriClient({
			list_port_forwards: [session("second", "kind-dev"), session("first", "kind-dev")],
		});
		const options = portForwardQueryOptions(client, {
			enabled: true,
			refetchInterval: 2_500,
		});

		expect(options.queryKey).toEqual(queryKeys.portForwards());
		expect(options.enabled).toBe(true);
		expect(options.refetchInterval).toBe(2_500);
		expect((await options.queryFn()).map((item) => item.id)).toEqual(["first", "second"]);
	});

	test("filters sessions by workspace contexts and kubeconfig source", () => {
		const workspace = createWorkspaceRecord({
			name: "Ops",
			clusterContext: "kind-dev",
			clusterContexts: ["kind-dev", "prod"],
			namespaces: [],
		});
		const sessions = [
			session("dev", "kind-dev"),
			session("prod", "prod"),
			session("other-source", "kind-dev", "kubeconfigSource=other"),
			session("other-context", "staging"),
		];

		expect(
			portForwardSessionsForWorkspace(
				sessions,
				workspace,
				"kubeconfigSource=default",
			).map((item) => item.id),
		).toEqual(["dev", "prod"]);
	});

	test("invalidates the shared query when reconnecting fails after stop", async () => {
		const calls: string[] = [];
		const client = createMockTauriClient({
			stop_port_forward: ({ sessionId }: JsonObject) => {
				calls.push(`stop:${String(sessionId)}`);
				return true;
			},
			start_pod_port_forward: () => {
				calls.push("start");
				throw new Error("restart failed");
			},
		});
		let invalidated: readonly unknown[] | null = null;
		let error = "";

		try {
			await reconnectPortForward({
				client,
				session: session("port-forward-1", "kind-dev"),
				invalidateQueries: async ({ queryKey }) => {
					invalidated = queryKey;
				},
			});
		} catch (caught) {
			error = caught instanceof Error ? caught.message : String(caught);
		}

		expect(calls).toEqual(["stop:port-forward-1", "start"]);
		expect(error).toBe("restart failed");
		expect(invalidated).toEqual(queryKeys.portForwards());
	});

	test("validates saved forward forms against workspace scope", () => {
		const workspace = createWorkspaceRecord({
			name: "Ops",
			clusterContext: "kind-dev",
			clusterContexts: ["kind-dev", "prod"],
			namespaces: ["payments"],
		});
		const values = {
			clusterContext: "staging",
			namespace: "payments",
			serviceName: "api",
			servicePort: "8080",
			localPort: "18080",
			label: "API",
		};

		expect(parseSavedPortForwardForWorkspace(values, workspace)).toEqual({
			field: "clusterContext",
			message: "Cluster context must be in the current workspace scope.",
		});
		expect(parseSavedPortForwardForWorkspace(
			{ ...values, clusterContext: "prod", servicePort: " " }, workspace,
		)).toEqual({ field: "servicePort", message: "Service port is required" });
		expect(parseSavedPortForwardForWorkspace(
			{ ...values, clusterContext: "prod", localPort: "1023" }, workspace,
		)).toEqual({ field: "localPort", message: "Local port must be between 1024 and 65535" });
		expect(
			parseSavedPortForwardForWorkspace(
				{ ...values, clusterContext: "prod" },
				workspace,
			),
		).toEqual({
			clusterContext: "prod",
			namespace: "payments",
			serviceName: "api",
			servicePort: 8080,
			localPort: 18080,
			label: "API",
		});
	});

	test("keeps restore eligibility scoped to caller-owned workspace state", () => {
		const workspace = createWorkspaceRecord({
			name: "Ops",
			clusterContext: "kind-dev",
			namespaces: ["payments"],
		});
		workspace.portForwards = [
			{
				id: "saved-1",
				clusterContext: "kind-dev",
				namespace: "payments",
				serviceName: "api",
				servicePort: 8080,
				createdAt: "2026-07-10T00:00:00Z",
				updatedAt: "2026-07-10T00:00:00Z",
			},
		];

		expect(
			shouldShowSavedPortForwardRestorePrompt({
				workspace,
				autoStart: false,
				dismissedWorkspaceId: workspace.id,
			}),
		).toBe(false);
		expect(
			shouldShowSavedPortForwardRestorePrompt({
				workspace,
				autoStart: false,
				dismissedWorkspaceId: "another-workspace",
			}),
		).toBe(true);

		const startedWorkspaceIds = new Set<string>();
		expect(
			shouldAutoStartSavedPortForwards({
				workspace,
				autoStart: true,
				startedWorkspaceIds,
			}),
		).toBe(true);
		startedWorkspaceIds.add(workspace.id);
		expect(
			shouldAutoStartSavedPortForwards({
				workspace,
				autoStart: true,
				startedWorkspaceIds,
			}),
		).toBe(false);
	});

	test("reuses a reconnecting listener even when an older matching session failed", async () => {
		const calls: string[] = [];
		const client = createMockTauriClient({
			stop_port_forward: () => { calls.push("stop"); return true; },
			start_pod_port_forward: () => { calls.push("start"); return session("new", "kind-dev"); },
		});
		const matching = {
			...session("existing", "kind-dev"),
			kubeconfigSourceKey: "kubeconfigEnv=OPS_CONFIG",
			targetKind: "Service",
			targetName: "api",
		};
		const result = await startSavedPortForward({
			client,
			workspaceId: "ops",
			portForward: {
				id: "saved-1",
				clusterContext: "kind-dev",
				namespace: "payments",
				serviceName: "api",
				servicePort: 8080,
				createdAt: matching.startedAt,
				updatedAt: matching.startedAt,
			},
			knownSessions: [
				{ ...matching, id: "failed", status: "error" },
				{ ...matching, status: "reconnecting" },
			],
			kubeconfigSource: "kubeconfigEnv=OPS_CONFIG",
			updateSavedPortForward: () => {},
			invalidateQueries: async () => {},
		});
		expect(calls).toEqual([]);
		expect(result.skipped).toBe(true);
		expect(result.session?.id).toBe("existing");
	});

	test("summarizes restore conflicts before generic failures", () => {
		expect(
			savedPortForwardStartFailureMessage([
				{ ok: false, conflict: true },
				{ ok: false },
			]),
		).toBe(
			"1 saved forward has local port conflicts. Review port forwards for details.",
		);
		expect(savedPortForwardStartFailureMessage([{ ok: false }])).toBe(
			"1 saved forward failed to start. Review port forwards for details.",
		);
		expect(savedPortForwardStartFailureMessage([{ ok: true }])).toBe(null);
	});

	test("replaces a matching failed session that uses the saved local port", async () => {
		const calls: string[] = [];
		const failedSession = {
			...session("failed", "kind-dev", "kubeconfigSource=default"),
			targetKind: "Service" as const,
			targetName: "api",
			status: "error" as const,
		};
		const startedSession = {
			...failedSession,
			id: "replacement",
			status: "listening" as const,
		};
		const client = createMockTauriClient({
			stop_port_forward: ({ sessionId }: JsonObject) => {
				calls.push(`stop:${String(sessionId)}`);
				return true;
			},
			start_pod_port_forward: () => {
				calls.push("start");
				return startedSession;
			},
		});
		const workspace = createWorkspaceRecord({
			name: "Ops",
			clusterContext: "kind-dev",
			namespaces: ["payments"],
		});

		const result = await startSavedPortForward({
			client,
			workspaceId: workspace.id,
			portForward: {
				id: "saved-1",
				clusterContext: "kind-dev",
				namespace: "payments",
				serviceName: "api",
				servicePort: 8080,
				localPort: 18080,
				createdAt: "2026-07-10T00:00:00Z",
				updatedAt: "2026-07-10T00:00:00Z",
			},
			knownSessions: [failedSession],
			kubeconfigSource: "kubeconfigSource=default",
			updateSavedPortForward: () => {},
			invalidateQueries: async () => {},
		});

		expect(calls).toEqual(["stop:failed", "start"]);
		expect(result.ok).toBe(true);
		expect(result.session?.id).toBe("replacement");
	});

	test("does not start a saved forward when active sessions cannot be listed", async () => {
		const client = createMockTauriClient({
			list_port_forwards: () => {
				throw new Error("session list unavailable");
			},
		});
		const workspace = createWorkspaceRecord({
			name: "Ops",
			clusterContext: "kind-dev",
			namespaces: ["payments"],
		});
		let error = "";

		try {
			await startSavedPortForward({
				client,
				workspaceId: workspace.id,
				portForward: {
					id: "saved-1",
					clusterContext: "kind-dev",
					namespace: "payments",
					serviceName: "api",
					servicePort: 8080,
					createdAt: "2026-07-10T00:00:00Z",
					updatedAt: "2026-07-10T00:00:00Z",
				},
				updateSavedPortForward: () => {},
				invalidateQueries: async () => {},
			});
		} catch (caught) {
			error = caught instanceof Error ? caught.message : String(caught);
		}

		expect(error).toBe(
			"session list unavailable",
		);
	});

	test("does not bulk-start saved forwards when active sessions cannot be listed", async () => {
		const client = createMockTauriClient({
			list_port_forwards: () => {
				throw new Error("session list unavailable");
			},
		});
		const workspace = createWorkspaceRecord({
			name: "Ops",
			clusterContext: "kind-dev",
			namespaces: ["payments"],
		});
		workspace.portForwards = [
			{
				id: "saved-1",
				clusterContext: "kind-dev",
				namespace: "payments",
				serviceName: "api",
				servicePort: 8080,
				createdAt: "2026-07-10T00:00:00Z",
				updatedAt: "2026-07-10T00:00:00Z",
			},
		];
		let error = "";

		try {
			await startSavedPortForwards({
				client,
				workspace,
				updateSavedPortForward: () => {},
				invalidateQueries: async () => {},
			});
		} catch (caught) {
			error = caught instanceof Error ? caught.message : String(caught);
		}

		expect(error).toBe(
			"session list unavailable",
		);
	});
});
