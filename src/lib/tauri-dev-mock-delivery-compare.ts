import type {
	DeliveryBasis,
	DeliveryController,
	DeliveryEvidence,
	DeliveryObjectRef,
	DeliveryProvider,
	DeliveryRevision,
	DeliveryTrace,
	DeliveryWorkload,
} from "./delivery-types";
import { mockHealthAssessment, now, res } from "./tauri-dev-mock-data";
import type { ResourceSummary } from "./types";

// The other side of `e2e/parity/scenarios/delivery-compare.json`: `admin@solid-k8s` is staging for
// workloads that `mock-dev` traces in `tauri-dev-mock-delivery.ts`.

const STAGING = "admin@solid-k8s";
const NEWEST = "9b7e4d2c81f05a3e6d9c2b1a0f8e7d6c5b4a3921";
const FLEET_OLD = "6f2d1c8a4b3e5d7f9081a2b3c4d5e6f708192a3b";
const FLEET_NEW = "82ca371d5e6f70819a2b3c4d5e6f708192a3b4c5";
const ARGO_API = "argoproj.io/v1alpha1";
const KUSTOMIZE_API = "kustomize.toolkit.fluxcd.io/v1";
const SOURCE_API = "source.toolkit.fluxcd.io/v1";

type Container = [name: string, image: string, digest: string];

const evidence = (basis: DeliveryBasis, object: DeliveryObjectRef, field: string, recordedAt?: string): DeliveryEvidence =>
	({ basis, object, field, ...(recordedAt && { recordedAt }) });

function rolledOut(object: DeliveryObjectRef, pod: string, containers: Container[]): DeliveryWorkload {
	return {
		object,
		templateImages: containers.map(([, image]) => image),
		pods: [{
			object: { cluster: object.cluster, apiVersion: "v1", kind: "Pod", namespace: object.namespace, name: pod },
			ready: true,
			containers: containers.map(([name, image, digest]) => ({ name, image, imageId: `${image.split(":")[0]}@sha256:${digest.repeat(64).slice(0, 64)}`, ready: true })),
		}],
		podsTruncated: false,
		rollout: "complete",
	};
}

/** A workload with one confirmed owner that applied something. */
function owned(provider: DeliveryProvider, owner: DeliveryObjectRef, workload: DeliveryWorkload, summary: string, rest: Pick<DeliveryController, "sources" | "revisions"> & Partial<DeliveryController>): Partial<DeliveryTrace> {
	const { object } = workload;
	const state = rest.state ?? "delivered";
	return {
		state,
		summary,
		claims: [{
			provider, kind: owner.kind, name: owner.name, namespace: owner.namespace, confirmation: "confirmed",
			evidence: evidence("declared", object, provider === "argo" ? 'metadata.annotations["argocd.argoproj.io/tracking-id"]' : 'metadata.labels["kustomize.toolkit.fluxcd.io/name"]'),
		}],
		controllers: [{
			provider,
			object: owner,
			state,
			statuses: [],
			destination: {
				state: "sameCluster",
				label: provider === "argo" ? "https://kubernetes.default.svc" : "The cluster Flux runs in",
				namespace: object.namespace,
				evidence: evidence("declared", owner, provider === "argo" ? "spec.destination.server" : "spec.kubeConfig"),
			},
			blockers: [],
			managedBy: [],
			managedWorkloads: [object],
			gaps: [],
			...rest,
		}],
		workloads: [workload],
	};
}

function argoRevisions(app: DeliveryObjectRef, applied: string, available = applied): DeliveryRevision[] {
	return [
		{ role: "configured", value: "main", sourceIndex: 0, evidence: evidence("declared", app, "spec.source.targetRevision") },
		{ role: "available", value: available, sourceIndex: 0, evidence: evidence("controllerReport", app, "status.sync.revision", now) },
		{ role: "applied", value: applied, sourceIndex: 0, evidence: evidence("controllerReport", app, "status.history[0].revision", "2026-06-27T08:15:00Z") },
	];
}

function comparedTraces(cluster: string): Map<string, Partial<DeliveryTrace>> {
	const ref = (apiVersion: string, kind: string, namespace: string, name: string): DeliveryObjectRef => ({ cluster, apiVersion, kind, namespace, name });
	const deployment = (namespace: string, name: string) => ref("apps/v1", "Deployment", namespace, name);
	const shop = ref(ARGO_API, "Application", "argocd", "shop");
	const certManager = ref(ARGO_API, "Application", "argocd", "platform-cert-manager");
	// Staging synced the newest commit. It changes nothing in production, so Argo CD only compared it there.
	const certManagerTrace = (summary: string, applied: string): [string, Partial<DeliveryTrace>] => ["Deployment/cert-manager/cert-manager", owned("argo", certManager,
		rolledOut(deployment("cert-manager", "cert-manager"), "cert-manager-65b765f58f-2w8cs", [["cert-manager", "example/cert-manager:1.19.0", "e3b1a7f4"]]),
		`Deployment cert-manager runs example/cert-manager:1.19.0. Application platform-cert-manager ${summary}`,
		{ sources: [{ label: "https://git.example.test/platform/fleet.git", path: "cert-manager" }], revisions: argoRevisions(certManager, applied, FLEET_NEW) })];
	const observability = ref(ARGO_API, "Application", "argocd", "observability");
	// Production moved to this repository without a change to its objects. Its history is of the old one, so it has no index.
	const grafanaTrace = (summary: string, revisions: DeliveryRevision[]): [string, Partial<DeliveryTrace>] => ["Deployment/monitoring/grafana", owned("argo", observability,
		rolledOut(deployment("monitoring", "grafana"), "grafana-5d7864bb9c-4twqz", [["grafana", "example/grafana:12.1.0", "8c5e2d90"]]),
		`Deployment grafana runs example/grafana:12.1.0. Application observability last applied ${summary}`,
		{ sources: [{ label: "https://git.example.test/platform/observability.git", path: "grafana" }], revisions })];
	if (cluster === "mock-dev") {
		return new Map([certManagerTrace("last applied 6f2d1c8. It found nothing to sync at 82ca371.", FLEET_OLD),
		grafanaTrace("6f2d1c8, which may be from an earlier source. It found nothing to sync at 82ca371.",
			argoRevisions(observability, FLEET_OLD, FLEET_NEW).map((revision) => revision.role === "applied" ? { ...revision, sourceIndex: undefined } : revision)), ["Deployment/payments/checkout-worker", owned("argo", shop,
			rolledOut(deployment("payments", "checkout-worker"), "checkout-worker-6bfbd7d5dd-9qj2f", [["worker", "example/checkout-worker:1.9.0", "5d2c71ae"]]),
			"Deployment checkout-worker runs example/checkout-worker:1.9.0. Application shop last applied 9b7e4d2.",
			{ sources: [{ label: "https://git.example.test/shop/deploy.git", path: "overlays/production" }], revisions: argoRevisions(shop, NEWEST) })]]);
	}
	if (cluster !== STAGING) return new Map();

	const operations = ref(ARGO_API, "Application", "argocd", "operations");
	const manualSync = "Automated sync is off for Application operations, so a person has to sync it";
	const tenants = ref(KUSTOMIZE_API, "Kustomization", "flux-system", "tenants");
	const tenantsRepository = ref(SOURCE_API, "GitRepository", "flux-system", "tenants");
	return new Map<string, Partial<DeliveryTrace>>([
		certManagerTrace("last applied 82ca371.", FLEET_NEW),
		grafanaTrace("82ca371.", argoRevisions(observability, FLEET_NEW)),
		["Deployment/payments/payments-api", owned("argo", shop,
			rolledOut(deployment("payments", "payments-api"), "payments-api-5c8f6d7b94-m7q2t", [["app", "example/payments-api:4.3.0", "a83f5b07"], ["sidecar", "example/sidecar:1.8.3", "b07c65d1"]]),
			"Deployment payments-api runs example/payments-api:4.3.0 and example/sidecar:1.8.3. Application shop last applied 9b7e4d2.",
			{ sources: [{ label: "https://git.example.test/shop/deploy.git", path: "overlays/staging" }], revisions: argoRevisions(shop, NEWEST) })],
		["Deployment/operations/operations", owned("argo", operations,
			rolledOut(deployment("operations", "operations"), "operations-6d5b9c7f48-w2x8k", [["app", "registry.example.test/operations:2.4.0", "19e4c6b2"]]),
			`Deployment operations runs registry.example.test/operations:2.4.0. Application operations last applied 6f2d1c8. 82ca371 is available. ${manualSync}.`,
			{
				state: "held",
				sources: [{ label: "https://git.example.test/platform/fleet.git", path: "operations" }],
				revisions: argoRevisions(operations, FLEET_OLD, FLEET_NEW),
				blockers: [{ kind: "manualSync", intentional: true, message: manualSync, evidence: [evidence("declared", operations, "spec.syncPolicy.automated")], inspect: operations }],
			})],
		["Deployment/tenant-catalog/catalog", owned("flux", tenants,
			rolledOut(deployment("tenant-catalog", "catalog"), "catalog-7b9f5d6c8-h4n6z", [["catalog", "example/catalog:2.1.0", "c4a0d913"]]),
			"Deployment catalog runs example/catalog:2.1.0. Kustomization tenants last applied main@sha1:82ca371.",
			{
				sources: [{ label: "https://git.example.test/tenants/staging.git", path: "./catalog", object: tenantsRepository }],
				revisions: [
					{ role: "configured", value: "main", sourceIndex: 0, evidence: evidence("declared", tenantsRepository, "spec.ref.branch") },
					{ role: "available", value: `main@sha1:${FLEET_NEW}`, sourceIndex: 0, evidence: evidence("controllerReport", tenantsRepository, "status.artifact.revision", now) },
					{ role: "applied", value: `main@sha1:${FLEET_NEW}`, sourceIndex: 0, evidence: evidence("controllerReport", tenants, "status.lastAppliedRevision") },
				],
			})],
		["Deployment/payments/checkout-worker", {
			identity: "replaced",
			summary: "Deployment checkout-worker was replaced. Reopen it to trace the new object.",
			gaps: [{ reason: "missing", message: "The Deployment you opened was replaced. checkout-worker now names a different object.", object: deployment("payments", "checkout-worker") }],
		}],
	]);
}

export const comparedTrace = (cluster: string, key: string): Partial<DeliveryTrace> | undefined => comparedTraces(cluster).get(key);

/** `[context, Kind/namespace/name]` of every trace here, for the GPUI fixture export. */
export const comparedDeliveryTargets = (): [string, string][] =>
	["mock-dev", STAGING].flatMap((cluster) => [...comparedTraces(cluster).keys()].map((key): [string, string] => [cluster, key]));

/** The staging object that a comparison opens and no mock list shows. */
export const comparedDeliveryObjects: ResourceSummary[] = [
	res("Application", "operations", "argocd", "unknown", undefined, "OutOfSync", undefined, "none", {
		cluster: STAGING, apiVersion: ARGO_API, group: "argoproj.io", version: "v1alpha1", plural: "applications", namespaced: true, dynamic: true,
		healthAssessment: mockHealthAssessment("notEvaluated", "OutOfSync"),
	}),
];
