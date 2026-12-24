import type { DeliveryObjectRef } from "@/lib/delivery-types";
import type { ResourceSummary } from "@/lib/types";

const WORKLOADS = new Map([
	["Pod", "v1"],
	["ReplicaSet", "apps/v1"],
	["Deployment", "apps/v1"],
	["StatefulSet", "apps/v1"],
	["DaemonSet", "apps/v1"],
]);

type Row = Pick<ResourceSummary, "cluster" | "kind" | "name"> & Partial<Pick<ResourceSummary, "namespace" | "uid" | "apiVersion">>;

const keyOf = ({ cluster, kind, namespace, name }: Row) => JSON.stringify([cluster, kind, namespace ?? "", name]);

let origin: { controller: string; workload: DeliveryObjectRef; opened: boolean } | null = null;

/** The object as a workload whose recovery can be read, or undefined for any other kind. */
export function recoveryWorkload(row: Row): DeliveryObjectRef | undefined {
	const apiVersion = WORKLOADS.get(row.kind);
	if (!apiVersion || (row.apiVersion && row.apiVersion !== apiVersion)) return undefined;
	return {
		cluster: row.cluster,
		apiVersion,
		kind: row.kind,
		name: row.name,
		...(row.namespace && { namespace: row.namespace }),
		...(row.uid && { uid: row.uid }),
	};
}

/** Remembers the workload a user leaves to look at the controller that delivers it. */
export function rememberRecoveryOrigin(controller: Row, from: Row): void {
	const workload = recoveryWorkload(from);
	origin = workload ? { controller: keyOf(controller), workload, opened: false } : null;
}

/** Every navigation reports what it opens. Only the one that leaves the workload keeps the origin. */
export function settleRecoveryOrigin(opened: Row | null): void {
	if (!origin) return;
	if (!opened || origin.opened || origin.controller !== keyOf(opened)) origin = null;
	else origin.opened = true;
}

/** Answers once, so opening the same controller from elsewhere later does not reuse it. */
export function takeRecoveryOrigin(controller: Row): DeliveryObjectRef | undefined {
	const found = origin?.controller === keyOf(controller) ? origin.workload : undefined;
	origin = null;
	return found;
}
