import type {
	HelmChartDetails,
	HelmChartSource,
	HelmChartVersion,
	HelmCrdEffect,
	HelmHookEffect,
	HelmReleaseOwner,
	HelmReleaseRevision,
	HelmValue,
	HelmValueChange,
} from "./helm-operations-types";
import type { PlanItem, PlanOperation } from "./plans-types";

// Data of the Helm operation mocks. Texts read as `commands/helm/operations` writes them.

export const RECORDED = "2026-06-29T10:00:00Z";
export const digest = (letter: string) => letter.repeat(64);

export const REPOSITORY: HelmChartSource = { id: "source-1", name: "Example charts", kind: "repository", url: "https://charts.example.test/stable", hasCredentials: false };
export const REGISTRY: HelmChartSource = { id: "source-2", name: "Example registry", kind: "registry", url: "oci://registry.example.test/charts", hasCredentials: true };

export const VERSIONS: HelmChartVersion[] = [
	{ version: "0.2.0", appVersion: "1.1.0", createdAt: RECORDED, deprecated: false },
	/** Its subchart is not packaged. */
	{ version: "0.2.0-incomplete", appVersion: "1.1.0", createdAt: RECORDED, deprecated: false },
	{ version: "0.1.0", appVersion: "1.0.0", createdAt: "2026-06-17T08:00:00Z", deprecated: false },
];

export function chart(version: string, origin: string): HelmChartDetails {
	const incomplete = version.endsWith("-incomplete");
	return {
		digest: digest(incomplete ? "c" : version === "0.1.0" ? "b" : "a"),
		origin,
		digestVerified: !origin.endsWith(".tgz"),
		chart: { name: "kubecove-operations", version, appVersion: version === "0.1.0" ? "1.0.0" : "1.1.0" },
		description: "Example operations service",
		kubeVersion: ">=1.30.0-0",
		deprecated: false,
		defaultValuesYaml: "# Pods to run\nreplicaCount: 2\nimage:\n  tag: \"\"\nauth:\n  password: \"\"\n",
		hasSchema: true,
		dependencies: [{ name: "common", version: "2.x.x", repository: "https://charts.example.test/stable", missing: incomplete }],
		crds: ["kubecove-operations/crds/schedules.yaml"],
		usesLookup: true,
	};
}

export const VALUES: HelmValue[] = [
	{ path: "auth.password", redacted: true },
	{ path: "replicaCount", value: "2", redacted: false },
];

export const VALUE_CHANGES: HelmValueChange[] = [
	{ path: "auth.password", change: "changed", redacted: true },
	{ path: "replicaCount", change: "changed", before: "2", after: "3", redacted: false },
];

export const FLUX_OWNER: HelmReleaseOwner = {
	controller: "flux",
	object: { apiVersion: "helm.toolkit.fluxcd.io/v2", kind: "HelmRelease", namespace: "flux-system", name: "metrics-gateway" },
	message: "Flux manages this release and can overwrite a direct change at its next reconcile.",
	durableSource: "HelmRelease flux-system/metrics-gateway: chart metrics-gateway, values in spec.values",
};

/** The newest three revisions of a release whose chart reads `name-1.2.3`. */
export function revisions(release: string, current: number, appVersion?: string): HelmReleaseRevision[] {
	const [, name = release, minor = "0.1", patch = "0"] = /^(.+)-(\d+\.\d+)\.(\d+)$/.exec(release) ?? [];
	const count = Math.min(current, 3);
	return Array.from({ length: count }, (_, index) => {
		const revision = current - index;
		return {
			revision,
			status: index ? "superseded" : "deployed",
			chart: { name, version: `${minor}.${Math.max(0, Number(patch) - index)}`, ...(appVersion && { appVersion }) },
			updatedAt: RECORDED,
			description: revision === 1 ? "Install complete" : "Upgrade complete",
		};
	});
}

function item(id: string, operation: PlanOperation, kind: string, name: string, namespace: string, fields: Partial<PlanItem> = {}): PlanItem {
	const apiVersion = kind === "Deployment" ? "apps/v1" : "v1";
	const effect = { create: `Create ${kind} ${namespace}/${name}.`, apply: `Update ${kind} ${namespace}/${name}.`, delete: `Delete ${kind} ${namespace}/${name}.` };
	return {
		id, operation, target: { apiVersion, kind, namespace, name }, review: "ready",
		// SAFETY: the callers below use these three operations only.
		effect: effect[operation as keyof typeof effect], notices: [], ...fields,
	};
}

const deployment = (name: string, namespace: string, replicas: number) =>
	`apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: ${name}\n  namespace: ${namespace}\nspec:\n  replicas: ${replicas}\n`;
const REDACTED = { partialReason: "The values of a Secret are not shown." };

/** The release with a long object list. Most of its objects stay the same. */
const LONG_RELEASE = "metrics-gateway";
const dashboards = (name: string, namespace: string) => Array.from({ length: 12 }, (_, index) =>
	item(`dashboard-${index + 1}`, "apply", "ConfigMap", `${name}-dashboard-${index + 1}`, namespace, { review: "unchanged", reason: "The dry run changes nothing." }));

export function changeItems(name: string, namespace: string, install: boolean): PlanItem[] {
	const operation = install ? "create" : "apply";
	return [
		...(name === LONG_RELEASE ? dashboards(name, namespace) : []),
		item("object-1", operation, "Secret", `${name}-auth`, namespace, REDACTED),
		item("object-2", install ? "create" : "apply", "Service", name, namespace, install ? {} : { review: "unchanged", reason: "The dry run changes nothing." }),
		item("object-3", operation, "Deployment", name, namespace, { ...(!install && { beforeYaml: deployment(name, namespace, 2) }), afterYaml: deployment(name, namespace, 3) }),
		...(install ? [] : [item("object-4", "delete", "ConfigMap", `${name}-legacy`, namespace)]),
	];
}

export function deleteItems(name: string, namespace: string): PlanItem[] {
	return [
		item("object-1", "delete", "Deployment", name, namespace),
		item("object-2", "delete", "Service", name, namespace),
		item("object-3", "delete", "Secret", `${name}-auth`, namespace, REDACTED),
		item("object-4", "delete", "PersistentVolumeClaim", `${name}-data`, namespace, {
			review: "excluded", reason: "Its helm.sh/resource-policy annotation is keep, so Helm leaves it in place.",
		}),
	];
}

export function hook(event: HelmHookEffect["event"], name: string, namespace: string): HelmHookEffect {
	const later = "before the next run and after it succeeds.";
	return {
		id: "hook-1",
		event,
		target: { apiVersion: "batch/v1", kind: "Job", namespace, name: `${name}-migrate` },
		weight: 0,
		// A failed rollback left its hook object behind.
		cleanup: event === "preRollback"
			? `Deletes the existing Job ${namespace}/${name}-migrate of this release first. The new object is deleted ${later}`
			: `Deleted ${later}`,
		effect: "Runs before the objects change. What its containers do is not known before they run.",
		manifestYaml: `apiVersion: batch/v1\nkind: Job\nmetadata:\n  name: ${name}-migrate\n  namespace: ${namespace}\n`,
	};
}

export const crd = (install: boolean): HelmCrdEffect => ({
	id: "crd-1",
	name: "schedules.example.test",
	state: install ? "create" : "kept",
	effect: install
		? "Create this CRD before everything else. An uninstall does not delete it."
		: "This CRD exists. Helm does not change CRDs in an upgrade.",
});
