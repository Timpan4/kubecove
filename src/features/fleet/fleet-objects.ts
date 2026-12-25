import { builtinTarget } from "@/features/resources/targetCatalog";
import type { DeliveryObjectRef } from "@/lib/delivery-types";
import type { ResourceSummary } from "@/lib/types";

/** The resource name of a kind, by the rule Kubernetes uses for its own kinds. */
function pluralOf(kind: string): string {
	const name = kind.toLowerCase();
	if (name === "endpoints") return name;
	if (name.endsWith("s")) return `${name}es`;
	return name.endsWith("y") ? `${name.slice(0, -1)}ies` : `${name}s`;
}

/** The detail to open for an object of a report, in the context it was read from. */
export function fleetObjectResource(ref: DeliveryObjectRef): ResourceSummary {
	const { cluster, apiVersion, kind, name, uid } = ref;
	const identity: ResourceSummary = {
		cluster, kind, name, namespace: ref.namespace ?? null, age: "", health: "unknown",
		...(apiVersion && { apiVersion }),
		...(uid && { uid }),
	};
	if (!apiVersion || builtinTarget(identity)) return identity;
	const [group, version] = apiVersion.includes("/") ? apiVersion.split("/") : ["", apiVersion];
	return { ...identity, group, version, plural: pluralOf(kind), namespaced: Boolean(ref.namespace), dynamic: true };
}

/** `Deployment payments/api on production`. */
export function fleetObjectTitle({ kind, namespace, name, cluster }: DeliveryObjectRef): string {
	return `${kind} ${namespace ? `${namespace}/` : ""}${name} on ${cluster}`;
}
