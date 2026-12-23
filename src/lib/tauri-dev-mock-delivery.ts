import type {
	DeliveryBasis,
	DeliveryClaim,
	DeliveryController,
	DeliveryEvidence,
	DeliveryObjectRef,
	DeliveryPod,
	DeliveryProvider,
	DeliveryRevision,
	DeliveryTrace,
	DeliveryWorkload,
} from "./delivery-types";
import type { MockArgs } from "./tauri-dev-mock-contract";
import { mockHealthAssessment, now, res } from "./tauri-dev-mock-data";
import type { ResourceSummary } from "./types";

// Delivery traces for existing mock resources (`e2e/parity/scenarios/delivery-trace.json`).
// Summaries read as `commands/delivery/verdict.rs` writes them.

const APPLIED = "3f2a9c1be07d45f6a8c1d2e3f4a5b6c7d8e9f0a1";
const PENDING = "9b7e4d2c81f05a3e6d9c2b1a0f8e7d6c5b4a3921";
const FLUX_APPLIED = "main@sha1:6f2d1c8a4b3e5d7f9081a2b3c4d5e6f708192a3b";
const FLUX_PENDING = "main@sha1:82ca371d5e6f70819a2b3c4d5e6f708192a3b4c5";
const HOLD_ENDS = "2026-06-29T18:00:00Z";
const ARGO_API = "argoproj.io/v1alpha1";
const KUSTOMIZE_API = "kustomize.toolkit.fluxcd.io/v1";
const HELM_API = "helm.toolkit.fluxcd.io/v2";
const SOURCE_API = "source.toolkit.fluxcd.io/v1";

const digest = (seed: string) => `sha256:${seed.repeat(64).slice(0, 64)}`;

function traces(cluster: string): Map<string, Partial<DeliveryTrace>> {
	const ref = (apiVersion: string, kind: string, namespace: string, name: string, uid?: string): DeliveryObjectRef =>
		({ cluster, apiVersion, kind, namespace, name, ...(uid && { uid }) });
	const from = (basis: DeliveryBasis) => (object: DeliveryObjectRef, field: string, recordedAt?: string): DeliveryEvidence =>
		({ basis, object, field, ...(recordedAt && { recordedAt }) });
	const report = from("controllerReport");
	const live = from("liveObservation");
	const declared = from("declared");
	const inferred = from("inferred");
	const claim = (provider: DeliveryProvider, owner: DeliveryObjectRef, object: DeliveryObjectRef, field: string, confirmation: DeliveryClaim["confirmation"] = "confirmed"): DeliveryClaim =>
		({ provider, kind: owner.kind, name: owner.name, namespace: owner.namespace, evidence: declared(object, field), confirmation });
	const controller = (provider: DeliveryProvider, object: DeliveryObjectRef, namespace: string, rest: Partial<DeliveryController>): DeliveryController => ({
		provider,
		object,
		state: "delivered",
		statuses: [],
		destination: {
			state: "sameCluster",
			label: provider === "argo" ? "https://kubernetes.default.svc" : "This cluster",
			namespace,
			evidence: declared(object, provider === "argo" ? "spec.destination.server" : "spec.kubeConfig"),
		},
		sources: [],
		revisions: [],
		blockers: [],
		managedBy: [],
		managedWorkloads: [],
		gaps: [],
		...rest,
	});
	const argoRevisions = (app: DeliveryObjectRef, applied: string, available = applied): DeliveryRevision[] => [
		{ role: "configured", value: "main", evidence: declared(app, "spec.source.targetRevision") },
		{ role: "available", value: available, evidence: report(app, "status.sync.revision", now) },
		{ role: "applied", value: applied, evidence: report(app, "status.history[0].revision", "2026-06-26T09:30:00Z") },
	];
	const pod = (object: DeliveryObjectRef, ready: boolean, ...containers: DeliveryPod["containers"]): DeliveryPod =>
		({ object, ready, containers: containers.map((container) => ({ reportedImage: container.image, ...container })) });
	const workload = (object: DeliveryObjectRef, templateImages: string[], rollout: DeliveryWorkload["rollout"], pods: DeliveryPod[]): DeliveryWorkload =>
		({ object, templateImages, pods, podsTruncated: false, rollout });

	const project = ref(ARGO_API, "AppProject", "argocd", "default");
	const shop = ref(ARGO_API, "Application", "argocd", "shop");
	const payments = ref("apps/v1", "Deployment", "payments", "payments-api", "mock-uid-1");
	const paymentsSet = ref("apps/v1", "ReplicaSet", "payments", "payments-api-7d9c9b7f8d", "mock-uid-payments-rs");
	const paymentsImages = [
		{ name: "app", image: "example/payments-api:4.2.0", imageId: `example/payments-api@${digest("4e1f9ac2")}`, ready: true },
		{ name: "sidecar", image: "example/sidecar:1.8.3", imageId: `example/sidecar@${digest("b07c65d1")}`, ready: true },
	];
	const paymentsPods = [
		ref("v1", "Pod", "payments", "payments-api-7d9c9b7f8d-k2r9p", "mock-uid-1"),
		ref("v1", "Pod", "payments", "payments-api-7d9c9b7f8d-x4m8v"),
	];
	const windowMessage = "The deny sync window \"0 6 * * 1-5\" in AppProject default is active for 12 hours";
	const held: Partial<DeliveryTrace> = {
		state: "held",
		summary: `Deployment payments-api runs example/payments-api:4.2.0 and example/sidecar:1.8.3. Application shop last applied 3f2a9c1. 9b7e4d2 is available. ${windowMessage}.`,
		claims: [claim("argo", shop, payments, "metadata.annotations[argocd.argoproj.io/tracking-id]")],
		controllers: [controller("argo", shop, "payments", {
			state: "held",
			sources: [{ label: "https://git.example.test/shop/deploy.git", path: "overlays/production" }],
			revisions: argoRevisions(shop, APPLIED, PENDING),
			statuses: [
				{ label: "Sync", value: "OutOfSync", evidence: report(shop, "status.sync.status", now) },
				{ label: "Health", value: "Healthy", evidence: report(shop, "status.health.status", now) },
			],
			blockers: [{
				kind: "syncWindow",
				intentional: true,
				message: windowMessage,
				evidence: [declared(project, "spec.syncWindows[0]"), inferred(project, "spec.syncWindows[0].schedule")],
				inspect: project,
				nextEligibleAt: HOLD_ENDS,
			}],
			managedWorkloads: [payments],
		})],
		workloads: [workload(payments, paymentsImages.map(({ image }) => image), "complete", paymentsPods.map((object) => pod(object, true, ...paymentsImages)))],
	};

	const platform = ref(KUSTOMIZE_API, "Kustomization", "flux-system", "platform");
	const infrastructure = ref(KUSTOMIZE_API, "Kustomization", "flux-system", "infrastructure", "mock-uid-infrastructure");
	const repository = ref(SOURCE_API, "GitRepository", "flux-system", "platform");
	const release = ref(HELM_API, "HelmRelease", "flux-system", "metrics-gateway");
	const gateway = ref("apps/v1", "Deployment", "platform", "metrics-gateway");
	const gatewaySet = ref("apps/v1", "ReplicaSet", "platform", "metrics-gateway-9f6d4f7c9", "mock-uid-metrics-gateway-rs");
	const gatewayPod = ref("v1", "Pod", "platform", "metrics-gateway-9f6d4f7c9-7j2p4", "mock-uid-metrics-gateway-pod");
	const gatewayImage = "registry.example.test/platform/observability/metrics-gateway-with-a-long-repository-name:1.4.2";
	const gatewayWorkload = workload(gateway, [gatewayImage], "complete", [
		pod(gatewayPod, true, { name: "gateway", image: gatewayImage, imageId: digest("c81d20fe"), ready: true }),
	]);
	const fluxSource = { label: "https://git.example.test/platform/fleet.git", path: "./clusters/production", object: repository };
	const fluxRevisions = (object: DeliveryObjectRef): DeliveryRevision[] => [
		{ role: "configured", value: "main", evidence: declared(repository, "spec.ref.branch") },
		{ role: "available", value: FLUX_PENDING, evidence: report(repository, "status.artifact.revision", now) },
		{ role: "attempted", value: FLUX_PENDING, evidence: report(object, "status.lastAttemptedRevision") },
		{ role: "applied", value: FLUX_APPLIED, evidence: report(object, "status.lastAppliedRevision") },
	];
	const dependencyMessage = "Kustomization flux-system/infrastructure is not ready";
	const platformController = controller("flux", platform, "platform", {
		state: "blocked",
		sources: [fluxSource],
		revisions: fluxRevisions(platform),
		statuses: [{ label: "Ready", value: "False, DependencyNotReady", message: "dependency 'flux-system/infrastructure' is not ready", evidence: report(platform, "status.conditions[Ready]", now) }],
		blockers: [{
			kind: "dependency",
			intentional: false,
			message: dependencyMessage,
			evidence: [declared(platform, "spec.dependsOn[0]"), report(infrastructure, "status.conditions[Ready]", now)],
			inspect: infrastructure,
		}],
		managedWorkloads: [gateway],
	});
	const infrastructureMessage = "Kustomization infrastructure failed: namespaces \"platform-storage\" is forbidden";
	const failedDependency: Partial<DeliveryTrace> = {
		state: "failed",
		summary: `Kustomization infrastructure last applied main@sha1:6f2d1c8. main@sha1:82ca371 is available. ${infrastructureMessage}.`,
		controllers: [controller("flux", infrastructure, "platform-storage", {
			state: "failed",
			sources: [fluxSource],
			revisions: fluxRevisions(infrastructure),
			statuses: [{ label: "Ready", value: "False, ReconciliationFailed", message: "namespaces \"platform-storage\" is forbidden", evidence: report(infrastructure, "status.conditions[Ready]", now) }],
			blockers: [{ kind: "reconcile", intentional: false, message: infrastructureMessage, evidence: [report(infrastructure, "status.conditions[Ready]", now)], inspect: infrastructure }],
		})],
	};
	const metricsApp = ref(ARGO_API, "Application", "argocd", "platform-metrics");
	const metricsController = controller("argo", metricsApp, "platform", {
		sources: [{ label: "https://git.example.test/platform/metrics.git", path: "deploy" }],
		revisions: argoRevisions(metricsApp, APPLIED),
		statuses: [{ label: "Sync", value: "Synced", evidence: report(metricsApp, "status.sync.status", now) }],
		managedWorkloads: [gateway],
	});
	const conflict: Partial<DeliveryTrace> = {
		summary: `Deployment metrics-gateway runs ${gatewayImage}. Application platform-metrics and Kustomization platform claim this workload, so its delivery is unverified.`,
		claims: [
			claim("argo", metricsApp, gateway, "metadata.annotations[argocd.argoproj.io/tracking-id]"),
			claim("flux", platform, gateway, "metadata.labels[kustomize.toolkit.fluxcd.io/name]", "unknown"),
		],
		claimsConflict: true,
		controllers: [
			metricsController,
			{ ...platformController, gaps: [{ reason: "truncated", message: "The Kustomization inventory is too large to check completely", object: platform }] },
		],
		workloads: [gatewayWorkload],
	};

	const operationsKs = ref(KUSTOMIZE_API, "Kustomization", "flux-system", "operations");
	const operations = ref("apps/v1", "Deployment", "operations", "operations");
	// The live ReplicaSet has another UID than this reference, as after a delete and recreate.
	const operationsSet = ref("apps/v1", "ReplicaSet", "operations", "operations-7f468cd8b8", "mock-uid-operations-rs");
	const operationsPod = ref("v1", "Pod", "operations", "operations-crashloop-7f468cd8b8-lab01");
	// The same rollout as `mockRolloutDiagnosis`: 2.4.0 crash loops while a Pod of 2.3.1 still serves.
	const servingPod = ref("v1", "Pod", "operations", "operations-5c9d7b6f44-t8n4w");
	const servingImage = "registry.example.test/operations:2.3.1";
	const operationsImage = "registry.example.test/operations:2.4.0";
	const crashMessage = "Deployment operations did not roll out: container app in Pod operations-crashloop-7f468cd8b8-lab01 reports CrashLoopBackOff";
	const rolloutFailed: Partial<DeliveryTrace> = {
		state: "failed",
		summary: `Deployment operations runs ${servingImage}. Kustomization operations last applied main@sha1:82ca371. ${crashMessage}.`,
		claims: [claim("flux", operationsKs, operations, "metadata.labels[kustomize.toolkit.fluxcd.io/name]")],
		controllers: [controller("flux", operationsKs, "operations", {
			sources: [{ ...fluxSource, path: "./operations" }],
			revisions: fluxRevisions(operationsKs).map((revision) => revision.role === "applied" ? { ...revision, value: FLUX_PENDING } : revision),
			statuses: [{ label: "Ready", value: "True, ReconciliationSucceeded", evidence: report(operationsKs, "status.conditions[Ready]", now) }],
			blockers: [{ kind: "rollout", intentional: false, message: crashMessage, evidence: [live(operationsPod, "status.containerStatuses[app].state")], inspect: operationsPod }],
			managedWorkloads: [operations],
		})],
		workloads: [workload(operations, [operationsImage], "failed", [
			{ ...pod(servingPod, true, { name: "app", image: servingImage, ready: true }), revision: "previous" },
			{ ...pod(operationsPod, false, { name: "app", image: operationsImage, ready: false, reason: "CrashLoopBackOff" }), revision: "current" },
		])],
	};

	const ingressApp = ref(ARGO_API, "Application", "argocd", "platform-ingress");
	const staging = "https://staging.example.test:6443";
	const remote: Partial<DeliveryTrace> = {
		summary: "Application platform-ingress last applied 3f2a9c1. The evidence does not show whether it was delivered.",
		controllers: [controller("argo", ingressApp, "traefik", {
			destination: { state: "unverified", label: staging, namespace: "traefik", evidence: declared(ingressApp, "spec.destination.server") },
			sources: [{ label: "https://git.example.test/platform/ingress.git", path: "overlays/staging" }],
			revisions: argoRevisions(ingressApp, APPLIED),
			statuses: [{ label: "Sync", value: "Synced", evidence: report(ingressApp, "status.sync.status", now) }],
			managedWorkloads: [ref("apps/v1", "Deployment", "traefik", "traefik")],
			gaps: [{ reason: "unavailable", message: `Running images are unverified because no context is known to be ${staging}` }],
		})],
	};

	const catalogApp = ref(ARGO_API, "Application", "argocd", "tenant-catalog");
	const catalog = ref("apps/v1", "Deployment", "tenant-catalog", "catalog");
	const denied: Partial<DeliveryTrace> = {
		summary: "What Deployment catalog runs is unverified. Application tenant-catalog last applied 3f2a9c1. The evidence does not show whether it was delivered.",
		claims: [claim("argo", catalogApp, catalog, "metadata.annotations[argocd.argoproj.io/tracking-id]")],
		controllers: [controller("argo", catalogApp, "tenant-catalog", {
			sources: [{ label: "https://git.example.test/tenants/catalog.git" }],
			revisions: argoRevisions(catalogApp, APPLIED),
			managedWorkloads: [catalog],
		})],
		workloads: [{ ...workload(catalog, ["example/catalog:2.0.1"], "unknown", []), podsTruncated: true }],
		gaps: [{ reason: "denied", message: "pods is forbidden: listing Pods in namespace tenant-catalog is not allowed", object: catalog }],
	};

	const todo = ref("apps/v1", "Deployment", "todo", "todo-web");
	const todoPod = ref("v1", "Pod", "todo", "todo-web-54b7f7bdbc-5g7dz", "mock-todo-web-pod");
	const unclaimed: Partial<DeliveryTrace> = {
		summary: "Deployment todo-web runs example/web:1.4.0. No Argo CD or Flux claim was found on it.",
		workloads: [workload(todo, ["example/web:1.4.0"], "complete", [pod(todoPod, true, { name: "web", image: "example/web:1.4.0", imageId: `example/web@${digest("77aa01bc")}`, ready: true })])],
	};
	const helm: Partial<DeliveryTrace> = {
		state: "delivered",
		summary: `Deployment metrics-gateway runs ${gatewayImage}. HelmRelease metrics-gateway last applied 1.4.2.`,
		controllers: [controller("flux", release, "platform", {
			sources: [{ label: "https://charts.example.test/platform, chart metrics-gateway" }],
			revisions: [
				{ role: "configured", value: "1.4.x", evidence: declared(release, "spec.chart.spec.version") },
				{ role: "attempted", value: "1.4.2", evidence: report(release, "status.lastAttemptedRevision") },
				{ role: "applied", value: "1.4.2", evidence: report(release, "status.history[0].chartVersion", "2026-06-26T09:30:00Z") },
			],
			managedBy: [claim("flux", platform, release, "metadata.labels[kustomize.toolkit.fluxcd.io/name]")],
			managedWorkloads: [gateway],
		})],
		workloads: [gatewayWorkload],
	};

	return new Map<string, Partial<DeliveryTrace>>([
		["Deployment/payments/payments-api", held],
		...paymentsPods.map((object): [string, Partial<DeliveryTrace>] => [`Pod/payments/${object.name}`, { ...held, ownerChain: [paymentsSet, payments] }]),
		["ReplicaSet/payments/payments-api-7d9c9b7f8d", { ...held, ownerChain: [payments] }],
		["Application/argocd/shop", { ...held, claims: [] }],
		["Kustomization/flux-system/platform", {
			state: "blocked",
			summary: `Deployment metrics-gateway runs ${gatewayImage}. Kustomization platform last applied main@sha1:6f2d1c8. main@sha1:82ca371 is available. ${dependencyMessage}.`,
			controllers: [platformController],
			workloads: [gatewayWorkload],
		}],
		["Kustomization/flux-system/infrastructure", failedDependency],
		["Kustomization/flux-system/operations", { ...rolloutFailed, claims: [] }],
		["HelmRelease/flux-system/metrics-gateway", helm],
		["Application/argocd/platform-metrics", {
			state: "delivered",
			summary: `Deployment metrics-gateway runs ${gatewayImage}. Application platform-metrics last applied 3f2a9c1.`,
			controllers: [metricsController],
			workloads: [gatewayWorkload],
		}],
		["Deployment/platform/metrics-gateway", conflict],
		[`Pod/platform/${gatewayPod.name}`, { ...conflict, ownerChain: [gatewaySet, gateway] }],
		["Deployment/operations/operations", rolloutFailed],
		[`Pod/operations/${operationsPod.name}`, { ...rolloutFailed, ownerChain: [operationsSet, operations] }],
		["Application/argocd/platform-ingress", remote],
		["Deployment/tenant-catalog/catalog", denied],
		["Application/argocd/tenant-catalog", { ...denied, claims: [] }],
		["Deployment/todo/todo-web", unclaimed],
		[`Pod/todo/${todoPod.name}`, { ...unclaimed, ownerChain: [todo] }],
	]);
}

/** `Kind/namespace/name` of every object in `mock-dev` with its own trace, for the GPUI fixture export. */
export const scriptedDeliveryTargets = (): string[] => [...traces("mock-dev").keys()];

/** As the backend answers for a UID that another object replaced. */
function replacedTrace(object: DeliveryObjectRef): Partial<DeliveryTrace> {
	return {
		identity: "replaced",
		summary: `${object.kind} ${object.name} was replaced. Reopen it to trace the new object.`,
		gaps: [{ reason: "missing", message: `The ${object.kind} you opened was replaced. ${object.name} now names a different object.`, object }],
	};
}

export function deliveryTraceMock({ clusterContext = "mock-dev", target }: MockArgs): DeliveryTrace {
	if (!target?.namespace) throw { kind: "validation", message: "A delivery trace needs a namespaced target" };
	const { apiVersion, kind, namespace, name, uid } = target;
	const liveUid = deliveryObject(clusterContext, kind, namespace, name)?.uid;
	const scripted = uid && liveUid && uid !== liveUid
		? replacedTrace({ cluster: clusterContext, apiVersion, kind, namespace, name, uid: liveUid })
		: clusterContext === "mock-dev" ? traces(clusterContext).get(`${kind}/${namespace}/${name}`) : undefined;
	return {
		cluster: clusterContext,
		readAt: now,
		target: { cluster: clusterContext, apiVersion, kind, namespace, name, uid },
		identity: uid ? "verified" : "nameOnly",
		ownerChain: [],
		state: "unverified",
		summary: "No Argo CD or Flux claim was found on it.",
		claims: [],
		claimsConflict: false,
		controllers: [],
		workloads: [],
		gaps: [],
		...scripted,
	};
}

const gitOpsObject = (apiVersion: string, kind: string, plural: string, namespace: string, name: string, status: string, uid?: string): ResourceSummary => {
	const [group, version] = apiVersion.split("/");
	return res(kind, name, namespace, "unknown", undefined, status, undefined, "none", {
		apiVersion, group, version, plural, namespaced: true, dynamic: true, uid,
		healthAssessment: mockHealthAssessment("notEvaluated", status),
	});
};

/** Objects a trace opens that no mock list shows. Their details exist, so no table gains a row. */
export const deliveryObjects: ResourceSummary[] = [
	gitOpsObject(ARGO_API, "Application", "applications", "argocd", "shop", "OutOfSync"),
	gitOpsObject(ARGO_API, "AppProject", "appprojects", "argocd", "default", "Active"),
	gitOpsObject(KUSTOMIZE_API, "Kustomization", "kustomizations", "flux-system", "infrastructure", "False", "mock-uid-infrastructure"),
	gitOpsObject(KUSTOMIZE_API, "Kustomization", "kustomizations", "flux-system", "operations", "True"),
	gitOpsObject(SOURCE_API, "GitRepository", "gitrepositories", "flux-system", "platform", "True"),
	...([
		["payments", "payments-api-7d9c9b7f8d", "mock-uid-payments-rs"],
		["platform", "metrics-gateway-9f6d4f7c9", "mock-uid-metrics-gateway-rs"],
		["operations", "operations-7f468cd8b8", "mock-uid-operations-rs-recreated"],
		["operations", "operations-5c9d7b6f44", "mock-uid-operations-5c9d7b6f44-replicaset"],
	] as const).map(([namespace, name, uid]) => res("ReplicaSet", name, namespace, "healthy", "1/1", "Ready", 0, "none", { apiVersion: "apps/v1", uid })),
];

export function deliveryObject(cluster: string | undefined, kind: string | undefined, namespace: string | null | undefined, name: string | undefined): ResourceSummary | undefined {
	const row = deliveryObjects.find((object) => object.kind === kind && object.namespace === namespace && object.name === name);
	return row && { ...row, cluster: cluster ?? row.cluster };
}
