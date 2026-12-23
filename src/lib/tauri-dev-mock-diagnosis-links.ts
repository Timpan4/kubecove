// Objects the diagnosis cases link to. They have nothing to explain themselves, but every link must open its own object.
import type { DeliveryObjectRef } from "./delivery-types";
import type { MockCase } from "./tauri-dev-mock-composition";
import { CLUSTER, clusterObject, details, ref } from "./tauri-dev-mock-diagnosis";
import type { JsonObject } from "./types";

const inCluster = (...args: Parameters<typeof clusterObject>): DeliveryObjectRef => {
	const { apiVersion, kind, name } = clusterObject(...args);
	return { cluster: CLUSTER, apiVersion, kind, name, uid: `mock-${name}` };
};
const link = (object: DeliveryObjectRef, status: string, ready?: string, body: JsonObject = {}): MockCase => ({ details: details(object, status, ready, body) });

const application = (name: string, sync: string, health: string): MockCase => {
	const object: DeliveryObjectRef = { cluster: CLUSTER, apiVersion: "argoproj.io/v1alpha1", kind: "Application", namespace: "argocd", name, uid: `mock-application-${name}` };
	const read = details(object, sync, undefined, { sync: { status: sync }, health: { status: health } });
	return { details: { ...read, summary: { ...read.summary, group: "argoproj.io", version: "v1alpha1", plural: "applications", namespaced: true, dynamic: true } } };
};

export const linkedCases: MockCase[] = [
	link(ref("Deployment", "reports-worker"), "Rolling out", "0/2", { replicas: 2 }),
	link(ref("ReplicaSet", "reports-worker-6c9d7f5b44"), "Scaling", "0/2", { replicas: 2 }),
	link(ref("HorizontalPodAutoscaler", "reports-worker"), "Active", undefined, { currentReplicas: 2, desiredReplicas: 4 }),
	link(inCluster("PersistentVolume", "pv-reports-scratch"), "Bound", undefined, { phase: "Bound" }),
	link(inCluster("StorageClass", "shared-nfs"), "Active"),
	link(ref("Job", "ledger-export-29431240"), "Complete", "1/1", { succeeded: 1, conditions: [{ type: "Complete", status: "True" }] }),
	link(ref("ReplicaSet", "ledger-import-7c8d6f9b5"), "Scaling", "0/1", { replicas: 1 }),
	link(ref("ReplicaSet", "invoice-renderer-6b7f9c4d8"), "Scaling", "0/1", { replicas: 1 }),
	link(ref("ReplicaSet", "invoice-renderer-58d4b7c6f"), "Ready", "1/1", { replicas: 1 }),
	link(ref("Deployment", "ledger-api"), "Ready", "1/1", { replicas: 1, readyReplicas: 1, availableReplicas: 1 }),
	link(ref("ReplicaSet", "ledger-api-5f6d7c8b9"), "Ready", "1/1", { replicas: 1, readyReplicas: 1 }),
	link(ref("Pod", "ledger-gateway-6f7c9d5b8-q5t2v", "mock-ledger-gateway-pod"), "Running", "0/1", {
		phase: "Running",
		conditions: [{ type: "Ready", status: "False", reason: "ContainersNotReady", message: "containers with unready status: [gateway]" }],
		containerStatuses: [{ name: "gateway", ready: false, restartCount: 0, state: { running: { startedAt: "2026-06-29T09:12:00Z" } } }],
	}),
	link(inCluster("PersistentVolume", "pv-ledger-api-cache"), "Bound", undefined, { phase: "Bound" }),
	application("ledger", "Synced", "Degraded"),
	application("invoices", "OutOfSync", "Degraded"),
];
