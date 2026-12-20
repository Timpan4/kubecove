import type { MockArgs } from "./tauri-dev-mock-contract";
import { resources } from "./tauri-dev-mock-data";
import type { WorkspaceEvents } from "./workspace-events";

const pod = resources.find((row) =>
	row.cluster === "mock-dev" && row.kind === "Pod" && row.namespace === "payments" &&
	row.name === "payments-api-7d9c9b7f8d-k2r9p"
);
if (!pod?.uid) throw new Error("Workspace events require the payments Pod UID");

const payments = {
	cluster: pod.cluster, apiVersion: "v1", kind: pod.kind,
	namespace: pod.namespace, name: pod.name, uid: pod.uid,
};

export const workspaceEvents: WorkspaceEvents = {
	partial: false,
	items: [
		{
			...payments,
			event: {
				namespace: "payments", eventType: "Warning", reason: "BackOff", message: "Back-off pulling image",
				count: 3, lastSeen: "1m", lastSeenAt: "2026-06-29T09:59:00Z", source: "kubelet",
			},
		},
		{
			...payments,
			uid: "previous-payments-api-pod",
			event: {
				namespace: "payments", eventType: "Normal", reason: "Pulled", message: "Pulled image",
				count: 1, lastSeen: "2m", lastSeenAt: "2026-06-29T09:58:00Z", source: "kubelet",
			},
		},
		{
			cluster: "mock-dev", apiVersion: "v1", kind: "Pod", namespace: "observability",
			name: "collector-0", uid: "deleted-observability-collector",
			event: {
				namespace: "observability", eventType: "Normal", reason: "Started", message: "Started container",
				count: 1, lastSeen: "3m", lastSeenAt: "2026-06-29T09:57:00Z", source: "kubelet",
			},
		},
	],
};

export function workspaceEventsFor({ clusterContext, namespace }: MockArgs): WorkspaceEvents {
	return {
		...workspaceEvents,
		items: workspaceEvents.items.filter((item) =>
			item.cluster === clusterContext && (namespace == null || item.namespace === namespace)
		),
	};
}
