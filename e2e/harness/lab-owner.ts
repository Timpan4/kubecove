import type { JsonObject, JsonValue } from "../../src/lib/types";

/** Marks every object the runner or a lab spec puts in a disposable cluster. The value is that cluster's exact name. */
export const ownerLabel = "kubecove.io/e2e-owner";

export type LabObject = {
	apiVersion: string;
	kind: string;
	metadata: { name: string; namespace?: string; labels?: Record<string, string>; annotations?: Record<string, string> };
	spec?: JsonObject;
	[field: string]: JsonValue | undefined;
};

export type LabRef = { kind: string; name: string; namespace?: string };

export function ownerValue(cluster: string) {
	if (!/^kubecove-(?:e2e|dev)-[a-zA-Z0-9-]*[a-zA-Z0-9]$/.test(cluster) || cluster.length > 63) throw new Error("the lab owner must be an exact runner cluster name that fits a label");
	return cluster;
}

type Template = { metadata?: { labels?: Record<string, string> } };

/** Adds the marker to an object, and to the Pods its template creates. */
export function markOwned<T extends LabObject>(object: T, owner: string): T {
	const label = { [ownerLabel]: ownerValue(owner) };
	const marked = structuredClone(object);
	marked.metadata.labels = { ...marked.metadata.labels, ...label };
	// SAFETY: a workload's `spec.template` has metadata.
	const spec = marked.spec as { template?: Template } | undefined;
	// Other kinds use `template` for something else.
	if (spec?.template && ["Deployment", "Job"].includes(marked.kind)) {
		spec.template.metadata = { ...spec.template.metadata, labels: { ...spec.template.metadata?.labels, ...label } };
	}
	return marked;
}

/** Refuses an object that another run or a person created, so cleanup never deletes by name alone. */
export function assertOwnedObject(object: Pick<LabObject, "kind" | "metadata">, owner: string) {
	if (object.metadata.labels?.[ownerLabel] !== ownerValue(owner)) {
		throw new Error(`refuse to change ${object.kind} ${object.metadata.name}: it does not carry this run's ownership marker`);
	}
}

export function deleteArgs(ref: LabRef) {
	if (!ref.kind || !ref.name) throw new Error("exact object cleanup requires a kind and a name");
	return ["delete", ref.kind, ref.name, ...(ref.namespace ? ["-n", ref.namespace] : []), "--ignore-not-found", "--wait=true", "--timeout=60s"];
}
