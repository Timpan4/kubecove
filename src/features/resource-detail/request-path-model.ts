import type { PathChange, PathFinding, PathObject, RequestPath, ResourceSummary, ServicePath } from "@/lib/types";
import type { ChipVariant } from "./constants";

const FOLLOWED_API_VERSIONS = new Map([
	["Service", "v1"],
	["Ingress", "networking.k8s.io/v1"],
]);

/** A custom resource can share the kind name, so the API version must match too. */
export function canFollowRequest(resource: ResourceSummary): boolean {
	const apiVersion = FOLLOWED_API_VERSIONS.get(resource.kind);
	return apiVersion !== undefined && !resource.dynamic && Boolean(resource.namespace) &&
		(!resource.apiVersion || resource.apiVersion === apiVersion);
}

export const SEVERITY = {
	break: { label: "First break", tone: "error" },
	warning: { label: "Warning", tone: "warning" },
	unverified: { label: "Unverified", tone: "neutral" },
} as const satisfies Record<PathFinding["severity"], { label: string; tone: ChipVariant }>;

/** The findings of a Service that none of its own routes already shows. */
export function unexplainedFindings({ routes }: Pick<RequestPath, "routes">, { service, findings }: ServicePath): PathFinding[] {
	const explained = routes.filter((route) => route.service === service.name).map(({ finding }) => finding);
	return findings.filter((finding) => !explained.some((routed) =>
		routed?.message === finding.message && routed.next?.name === finding.next?.name
	));
}

export function changeText({ workload, revision, createdAt }: PathChange, formatTime: (timestamp: string) => string): string {
	const name = `${workload.kind} ${workload.name}`;
	const change = revision ? `Revision ${revision} of ${name}` : name;
	return createdAt ? `${change}. ReplicaSet created ${formatTime(createdAt)}.` : `${change}.`;
}

/** The row to open for an object on the path, in the context the path was read from. */
export function pathObjectResource(object: PathObject, cluster: string): ResourceSummary {
	const { apiVersion, kind, namespace, name } = object;
	const row: ResourceSummary = {
		apiVersion, kind, namespace, name, cluster,
		uid: object.uid ?? undefined, age: "", health: "unknown", healthAssessment: null,
	};
	// EndpointSlices have no built-in details view, so they open as a discovered kind.
	return kind === "EndpointSlice"
		? { ...row, group: "discovery.k8s.io", version: "v1", plural: "endpointslices", namespaced: true, dynamic: true }
		: row;
}
