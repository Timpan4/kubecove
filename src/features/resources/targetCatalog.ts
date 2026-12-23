import { type AnyKind, CLUSTER_SCOPED_KINDS, type DiscoveredResourceKind, type ResourceSummary, SUPPORTED_KINDS } from "@/lib/types";

// list_resource_kinds returns CRDs only. These are the table entries in
// commands/builtin_kinds.rs, keyed by the same kinds the workspace can list.
const builtin = {
	Pod: ["", "pods"],
	Deployment: ["apps", "deployments"],
	ReplicaSet: ["apps", "replicasets"],
	StatefulSet: ["apps", "statefulsets"],
	DaemonSet: ["apps", "daemonsets"],
	Service: ["", "services"],
	Ingress: ["networking.k8s.io", "ingresses"],
	NetworkPolicy: ["networking.k8s.io", "networkpolicies"],
	ConfigMap: ["", "configmaps"],
	Secret: ["", "secrets"],
	PersistentVolumeClaim: ["", "persistentvolumeclaims"],
	Job: ["batch", "jobs"],
	CronJob: ["batch", "cronjobs"],
	HorizontalPodAutoscaler: ["autoscaling", "horizontalpodautoscalers", "v2"],
	PodDisruptionBudget: ["policy", "poddisruptionbudgets"],
	ResourceQuota: ["", "resourcequotas"],
	Node: ["", "nodes"],
	StorageClass: ["storage.k8s.io", "storageclasses"],
	PersistentVolume: ["", "persistentvolumes"],
	CustomResourceDefinition: ["apiextensions.k8s.io", "customresourcedefinitions"],
} satisfies Record<AnyKind, [group: string, plural: string, version?: string]>;

export function resourceKey(group: string, plural: string): string {
	return group ? `${plural}.${group}` : plural;
}

type TargetKind = Pick<ResourceSummary, "kind" | "group" | "apiVersion">;

function apiGroup(apiVersion: string) {
	const slash = apiVersion.indexOf("/");
	return slash < 0 ? "" : apiVersion.slice(0, slash);
}

export function resourceGroup(row: TargetKind): string {
	return row.group ?? apiGroup(row.apiVersion ?? "");
}

function isBuiltinKind(kind: string): kind is AnyKind {
	return Object.hasOwn(builtin, kind);
}

function builtinDescriptor(kind: AnyKind) {
	const [group, plural, version = "v1"] = builtin[kind];
	return { group, plural, apiVersion: group ? `${group}/${version}` : version };
}

export function builtinTarget(row: TargetKind) {
	if (!isBuiltinKind(row.kind)) return;
	const { group, plural, apiVersion } = builtinDescriptor(row.kind);
	if (row.apiVersion !== apiVersion || resourceGroup(row).trim() !== group) return;
	return { plural, namespaced: SUPPORTED_KINDS.some((kind) => kind === row.kind) };
}

export function targetCatalog(cluster: string, discovered: readonly DiscoveredResourceKind[]) {
	const resources = new Map<string, boolean>();
	const byKind = new Map<string, string>();
	const rows: ResourceSummary[] = [];
	const namespaces = new Set<string>();

	function addBuiltin(kind: AnyKind, namespaced: boolean) {
		const { group, plural, apiVersion } = builtinDescriptor(kind);
		resources.set(resourceKey(group, plural), namespaced);
		byKind.set(`${apiVersion}/${kind}`, plural);
	}
	if (cluster) {
		for (const kind of SUPPORTED_KINDS) addBuiltin(kind, true);
		for (const kind of CLUSTER_SCOPED_KINDS) addBuiltin(kind, false);
		for (const kind of discovered) {
			resources.set(resourceKey(kind.group, kind.plural), kind.namespaced);
			byKind.set(`${kind.apiVersion}/${kind.kind}`, kind.plural);
		}
	}

	function names(namespace: string, matches: (row: ResourceSummary) => boolean) {
		const names = new Set<string>();
		for (const row of rows) {
			if ((row.namespace ?? "") === namespace && matches(row)) names.add(row.name);
		}
		return [...names].sort();
	}

	return {
		resources,
		namespaces,
		names,
		add(row: ResourceSummary) {
			if (!cluster || row.cluster !== cluster) return;
			if (row.apiVersion && row.group !== undefined && apiGroup(row.apiVersion) !== row.group) return;
			if (row.namespace) namespaces.add(row.namespace);
			if (row.plural) {
				const key = resourceKey(resourceGroup(row), row.plural);
				if (!resources.has(key)) resources.set(key, row.namespaced ?? !!row.namespace);
			}
			rows.push(row);
		},
		resourceNames(namespace: string, group: string, plural: string) {
			return names(namespace, (row) => {
				if (resourceGroup(row) !== group) return false;
				return (row.plural ?? byKind.get(`${row.apiVersion}/${row.kind}`)) === plural;
			});
		},
	};
}
