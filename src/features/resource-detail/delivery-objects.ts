import type { DeliveryObjectRef, DeliveryTraceTarget } from "@/lib/delivery-types";
import type { ResourceSummary } from "@/lib/types";

// The objects a delivery trace names. `rust/gpui/src/inspector/delivery_trace/objects.rs` says the same.

export const WORKLOAD_VERSIONS = new Map([
	["Pod", "v1"],
	["ReplicaSet", "apps/v1"],
	["Deployment", "apps/v1"],
	["StatefulSet", "apps/v1"],
	["DaemonSet", "apps/v1"],
]);
/** Other built-in kinds a failed sync can point to. */
const BUILTIN_VERSIONS = new Map([
	...WORKLOAD_VERSIONS,
	["Service", "v1"],
	["ConfigMap", "v1"],
	["Secret", "v1"],
	["PersistentVolumeClaim", "v1"],
	["Job", "batch/v1"],
	["CronJob", "batch/v1"],
	["Ingress", "networking.k8s.io/v1"],
]);
const CONTROLLERS = new Set([
	"argoproj.io/Application",
	"kustomize.toolkit.fluxcd.io/Kustomization",
	"helm.toolkit.fluxcd.io/HelmRelease",
]);
/** GitOps kinds a trace can point to, by API group and kind, with their plural. All are namespaced. */
const GITOPS_PLURALS = new Map([
	["argoproj.io/Application", "applications"],
	["argoproj.io/ApplicationSet", "applicationsets"],
	["argoproj.io/AppProject", "appprojects"],
	["kustomize.toolkit.fluxcd.io/Kustomization", "kustomizations"],
	["helm.toolkit.fluxcd.io/HelmRelease", "helmreleases"],
	["source.toolkit.fluxcd.io/GitRepository", "gitrepositories"],
	["source.toolkit.fluxcd.io/OCIRepository", "ocirepositories"],
	["source.toolkit.fluxcd.io/HelmRepository", "helmrepositories"],
	["source.toolkit.fluxcd.io/HelmChart", "helmcharts"],
	["source.toolkit.fluxcd.io/Bucket", "buckets"],
	["source.toolkit.fluxcd.io/ExternalArtifact", "externalartifacts"],
	["source.extensions.fluxcd.io/ArtifactGenerator", "artifactgenerators"],
]);

function groupKind(apiVersion: string, kind: string): string {
	return `${apiVersion.split("/", 1)[0]}/${kind}`;
}

/** What to trace for an open resource, or null when it has no Delivery section. */
export function deliveryTarget(resource: ResourceSummary, uid: string | undefined): DeliveryTraceTarget | null {
	const { apiVersion, kind, name, namespace } = resource;
	if (!namespace) return null;
	const target = { kind, namespace, name, ...(uid && { uid }) };
	if (!resource.dynamic) {
		const version = WORKLOAD_VERSIONS.get(kind);
		if (!version || (apiVersion && apiVersion !== version)) return null;
		return { role: "workload", apiVersion: version, ...target };
	}
	return apiVersion && CONTROLLERS.has(groupKind(apiVersion, kind)) ? { role: "controller", apiVersion, ...target } : null;
}

/** The detail to open for a reference, or null when KubeCove has no page for its kind. */
export function deliveryObjectResource(ref: DeliveryObjectRef): ResourceSummary | null {
	if (!ref.namespace) return null;
	const identity = {
		cluster: ref.cluster,
		kind: ref.kind,
		name: ref.name,
		namespace: ref.namespace,
		...(ref.uid && { uid: ref.uid }),
		age: "",
		health: "unknown",
	} satisfies Partial<ResourceSummary>;
	const builtinVersion = BUILTIN_VERSIONS.get(ref.kind);
	// Only workloads are named without a version. Another built-in kind can be one of another group.
	if (builtinVersion && (ref.apiVersion === builtinVersion || (!ref.apiVersion && WORKLOAD_VERSIONS.has(ref.kind)))) {
		return { ...identity, apiVersion: builtinVersion };
	}
	const [group, version] = (ref.apiVersion ?? "").split("/");
	const plural = GITOPS_PLURALS.get(`${group}/${ref.kind}`);
	if (!plural || !version) return null;
	return { ...identity, apiVersion: `${group}/${version}`, group, version, plural, namespaced: true, dynamic: true };
}

/** Whether a kind is Argo CD's or Flux's own, which lives beside its controller and not at the destination. */
export function isGitOpsObject(ref: DeliveryObjectRef): boolean {
	return GITOPS_PLURALS.has(groupKind(ref.apiVersion ?? "", ref.kind));
}

/** Whether two references name one object. A UID is compared only when both have one. */
export function sameObject(a: DeliveryObjectRef, b: DeliveryObjectRef): boolean {
	return a.cluster === b.cluster && a.kind === b.kind && a.namespace === b.namespace && a.name === b.name
		&& groupKind(a.apiVersion ?? b.apiVersion ?? "", a.kind) === groupKind(b.apiVersion ?? a.apiVersion ?? "", b.kind);
}

export function objectLabel(ref: Pick<DeliveryObjectRef, "kind" | "namespace" | "name">): string {
	return `${ref.kind} ${ref.namespace ? `${ref.namespace}/` : ""}${ref.name}`;
}
