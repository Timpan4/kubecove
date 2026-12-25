import type {
	DeliveryBasis,
	DeliveryClaim,
	DeliveryController,
	DeliveryEvidence,
	DeliveryGenerator,
	DeliveryObjectRef,
	DeliveryParent,
	DeliveryPod,
	DeliveryProvider,
	DeliveryRevision,
	DeliveryStatusFact,
	DeliveryTrace,
	DeliveryWorkload,
} from "./delivery-types";
import type { MockArgs } from "./tauri-dev-mock-contract";
import { mockHealthAssessment, now, res } from "./tauri-dev-mock-data";
import { comparedDeliveryObjects, comparedTrace } from "./tauri-dev-mock-delivery-compare";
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

const TRACKING_ID = 'metadata.annotations["argocd.argoproj.io/tracking-id"]';
const FLUX_NAME = 'metadata.labels["kustomize.toolkit.fluxcd.io/name"]';
const RECORDED = "2026-06-26T09:30:00Z";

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
			label: provider === "argo" ? "https://kubernetes.default.svc" : "The cluster Flux runs in",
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
		{ role: "configured", value: "main", sourceIndex: 0, evidence: declared(app, "spec.source.targetRevision") },
		{ role: "available", value: available, sourceIndex: 0, evidence: report(app, "status.sync.revision", now) },
		{ role: "attempted", value: applied, sourceIndex: 0, evidence: report(app, "status.operationState.syncResult.revision", RECORDED) },
		{ role: "applied", value: applied, sourceIndex: 0, evidence: report(app, "status.history[0].revision", RECORDED) },
	];
	const pod = (object: DeliveryObjectRef, ready: boolean, ...containers: DeliveryPod["containers"]): DeliveryPod =>
		({ object, ready, containers: containers.map((container) => ({ reportedImage: container.image, ...container })) });
	const workload = (object: DeliveryObjectRef, templateImages: string[], rollout: DeliveryWorkload["rollout"], pods: DeliveryPod[]): DeliveryWorkload =>
		({ object, templateImages, pods, podsTruncated: false, rollout });

	const argoStatuses = (app: DeliveryObjectRef, sync: string, health = "Healthy"): DeliveryStatusFact[] => [
		{ label: "Sync", value: sync, evidence: report(app, "status.sync.status", now) },
		{ label: "Health", value: health, evidence: report(app, "status.health.status", RECORDED) },
		{ label: "Operation", value: "Succeeded", message: "successfully synced (all tasks run)", evidence: report(app, "status.operationState.phase", RECORDED) },
	];
	const suspended = (object: DeliveryObjectRef, value = "False"): DeliveryStatusFact =>
		({ label: "Suspended", value, evidence: declared(object, "spec.suspend") });

	const project = ref(ARGO_API, "AppProject", "argocd", "default", "mock-uid-project-default");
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
	const windowMessage = "Project default denies automated sync: deny window 0 (0 6 * * 1-5, lasts 12h, UTC) is active. A manual sync is allowed";
	const held: Partial<DeliveryTrace> = {
		state: "held",
		summary: `Deployment payments-api runs example/payments-api:4.2.0 and example/sidecar:1.8.3. Application shop last applied 3f2a9c1. 9b7e4d2 is available. ${windowMessage}.`,
		claims: [claim("argo", shop, payments, TRACKING_ID)],
		controllers: [controller("argo", shop, "payments", {
			state: "held",
			sources: [{ label: "https://git.example.test/shop/deploy.git", path: "overlays/production" }],
			revisions: argoRevisions(shop, APPLIED, PENDING),
			statuses: argoStatuses(shop, "OutOfSync"),
			blockers: [{
				kind: "syncWindow",
				intentional: true,
				message: windowMessage,
				evidence: [inferred(project, "spec.syncWindows[0]")],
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
		{ role: "configured", value: "main", sourceIndex: 0, evidence: declared(repository, "spec.ref.branch") },
		{ role: "available", value: FLUX_PENDING, sourceIndex: 0, evidence: report(repository, "status.artifact.revision", now) },
		{ role: "attempted", value: FLUX_PENDING, sourceIndex: 0, evidence: report(object, "status.lastAttemptedRevision") },
		{ role: "applied", value: FLUX_APPLIED, sourceIndex: 0, evidence: report(object, "status.lastAppliedRevision") },
	];
	const forbidden = "ReconciliationFailed: namespaces \"platform-storage\" is forbidden";
	const dependencyMessage = `Dependency Kustomization flux-system/infrastructure is not ready: ${forbidden}`;
	const platformController = controller("flux", platform, "platform", {
		state: "blocked",
		sources: [fluxSource],
		revisions: fluxRevisions(platform),
		statuses: [
			{ label: "Ready", value: "False", message: "DependencyNotReady: dependency 'flux-system/infrastructure' is not ready", evidence: report(platform, "status.conditions[Ready]", now) },
			suspended(platform),
		],
		blockers: [{
			kind: "dependency",
			intentional: false,
			message: dependencyMessage,
			evidence: [declared(platform, "spec.dependsOn[0]"), report(platform, "status.conditions[Ready]", now), report(infrastructure, "status.conditions[Ready]", now)],
			inspect: infrastructure,
		}],
		managedWorkloads: [gateway],
	});
	const infrastructureMessage = `Kustomization flux-system/infrastructure failed: ${forbidden}`;
	const failedDependency: Partial<DeliveryTrace> = {
		state: "failed",
		summary: `Kustomization infrastructure last applied main@sha1:6f2d1c8. main@sha1:82ca371 is available. ${infrastructureMessage}.`,
		controllers: [controller("flux", infrastructure, "platform-storage", {
			state: "failed",
			sources: [fluxSource],
			revisions: fluxRevisions(infrastructure),
			statuses: [{ label: "Ready", value: "False", message: forbidden, evidence: report(infrastructure, "status.conditions[Ready]", now) }, suspended(infrastructure)],
			blockers: [{ kind: "reconcile", intentional: false, message: infrastructureMessage, evidence: [report(infrastructure, "status.conditions[Ready]", now)], inspect: infrastructure }],
		})],
	};
	const metricsApp = ref(ARGO_API, "Application", "argocd", "platform-metrics");
	const metricsController = controller("argo", metricsApp, "platform", {
		sources: [{ label: "https://git.example.test/platform/metrics.git", path: "deploy" }],
		revisions: argoRevisions(metricsApp, APPLIED),
		statuses: argoStatuses(metricsApp, "Synced"),
		managedWorkloads: [gateway],
	});
	const conflict: Partial<DeliveryTrace> = {
		summary: `Deployment metrics-gateway runs ${gatewayImage}. Application platform-metrics and Kustomization platform claim this workload, so its delivery is unverified.`,
		claims: [
			claim("argo", metricsApp, gateway, TRACKING_ID),
			claim("flux", platform, gateway, FLUX_NAME, "unknown"),
		],
		claimsConflict: true,
		controllers: [
			metricsController,
			{ ...platformController, gaps: [{ reason: "truncated", message: "Read 2048 of 2310 inventory entries. The rest are unverified.", object: platform }] },
		],
		workloads: [gatewayWorkload],
	};

	const operationsKs = ref(KUSTOMIZE_API, "Kustomization", "flux-system", "operations");
	const operations = ref("apps/v1", "Deployment", "operations", "operations");
	// The live ReplicaSet has another UID than this reference, as after a delete and recreate.
	const operationsSet = ref("apps/v1", "ReplicaSet", "operations", "operations-7f468cd8b8", "mock-uid-operations-rs");
	const operationsPod = ref("v1", "Pod", "operations", "operations-crashloop-7f468cd8b8-lab01", "mock-uid-operations-crashloop-7f468cd8b8-lab01-pod");
	// The same rollout as `mockRolloutDiagnosis`: 2.4.0 crash loops while a Pod of 2.3.1 still serves.
	// A Pod of an even older revision fails for its own reason, which is not why the rollout is stuck.
	const operationsImage = "registry.example.test/operations:2.4.0";
	const servingImage = "registry.example.test/operations:2.3.1";
	const servingPod = ref("v1", "Pod", "operations", "operations-5c9d7b6f44-t8n4w");
	const operationsOldPod = ref("v1", "Pod", "operations", "operations-66b8f5d9c7-old01");
	const crashMessage = "Deployment operations did not roll out: container app in Pod operations-crashloop-7f468cd8b8-lab01 reports CrashLoopBackOff";
	const rolloutFailed: Partial<DeliveryTrace> = {
		state: "failed",
		summary: `Deployment operations runs ${servingImage}. Kustomization operations last applied main@sha1:82ca371. ${crashMessage}.`,
		claims: [claim("flux", operationsKs, operations, FLUX_NAME)],
		controllers: [controller("flux", operationsKs, "operations", {
			sources: [{ ...fluxSource, path: "./operations" }],
			revisions: fluxRevisions(operationsKs).map((revision) => revision.role === "applied" ? { ...revision, value: FLUX_PENDING } : revision),
			statuses: [{ label: "Ready", value: "True", message: "ReconciliationSucceeded: Applied revision: main@sha1:82ca371d", evidence: report(operationsKs, "status.conditions[Ready]", now) }, suspended(operationsKs)],
			blockers: [{ kind: "rollout", intentional: false, message: crashMessage, evidence: [live(operationsPod, "status.containerStatuses[app].state")], inspect: operationsPod }],
			managedWorkloads: [operations],
		})],
		workloads: [workload(operations, [operationsImage], "failed", [
			{ ...pod(operationsOldPod, false, { name: "app", image: "registry.example.test/operations:2.3.0", ready: false, reason: "ImagePullBackOff" }), revision: "previous" },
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
			statuses: argoStatuses(ingressApp, "Synced"),
			managedWorkloads: [ref("apps/v1", "Deployment", "traefik", "traefik")],
			gaps: [{
				reason: "notReported",
				message: `The Application deploys to ${staging}, which no verified context maps to. Objects with the same name here are not its workloads.`,
				object: ingressApp,
			}],
		})],
	};

	const catalogApp = ref(ARGO_API, "Application", "argocd", "tenant-catalog");
	const tenants = ref(ARGO_API, "ApplicationSet", "argocd", "tenants", "mock-uid-tenants");
	const rootApp = ref(ARGO_API, "Application", "argocd", "root-application");
	const generator = (kind: string, field: string): DeliveryGenerator => ({ kind, evidence: declared(tenants, field) });
	const generatedBy = live(catalogApp, "metadata.ownerReferences[0]");
	const tenantParents: DeliveryParent[] = [
		{
			relation: "generatedBy",
			object: tenants,
			child: catalogApp,
			confirmation: "confirmed",
			evidence: [generatedBy, live(tenants, "metadata.uid")],
			generators: [
				generator("matrix", "spec.generators[0].matrix"),
				generator("list", "spec.generators[0].matrix.generators[0].list"),
				generator("git", "spec.generators[0].matrix.generators[1].git"),
			],
			overwrite: {
				effect: "resets",
				message: "ApplicationSet tenants resets a direct edit to Application tenant-catalog to its template, except in the fields it ignores or preserves. A policy set on the ApplicationSet controller itself is not read here and can take precedence.",
				exceptions: ["/spec/source/targetRevision", 'metadata.annotations["example.test/owner"]'],
				evidence: [declared(tenants, "spec.template"), declared(tenants, "spec.ignoreApplicationDifferences[0]"), declared(tenants, "spec.preservedFields.annotations")],
			},
		},
		{
			relation: "managedBy",
			object: rootApp,
			child: tenants,
			confirmation: "confirmed",
			evidence: [declared(tenants, TRACKING_ID), report(rootApp, "status.resources[3]")],
			overwrite: {
				effect: "resets",
				message: "Application root-application self-heals, so it resets a direct edit to a field of ApplicationSet tenants that its source sets.",
				evidence: [declared(rootApp, "spec.syncPolicy.automated.selfHeal")],
			},
		},
	];
	const catalog = ref("apps/v1", "Deployment", "tenant-catalog", "catalog");
	const denied: Partial<DeliveryTrace> = {
		summary: "What Deployment catalog runs is unverified. Application tenant-catalog last applied 3f2a9c1. The evidence does not show whether it was delivered.",
		claims: [claim("argo", catalogApp, catalog, TRACKING_ID)],
		controllers: [controller("argo", catalogApp, "tenant-catalog", {
			sources: [{ label: "https://git.example.test/tenants/catalog.git" }],
			revisions: argoRevisions(catalogApp, APPLIED),
			statuses: argoStatuses(catalogApp, "Synced"),
			managedBy: [{ ...claim("argo", tenants, catalogApp, ""), evidence: generatedBy }],
			managedWorkloads: [catalog],
			lineage: { parents: tenantParents, sourceRoles: [] },
		})],
		workloads: [{ ...workload(catalog, ["example/catalog:2.0.1"], "unknown", []), podsTruncated: true }],
		gaps: [{ reason: "denied", message: "You have no permission to list Pods in tenant-catalog. What runs is unverified.", object: catalog }],
	};

	// A chart whose values come from a second repository, and a new revision that waits for a person.
	const storageApp = ref(ARGO_API, "Application", "argocd", "platform-storage");
	const storageMessage = "Automated sync is off, so a person has to start the sync";
	const storageRevision = (role: DeliveryRevision["role"], values: [string, string], field: (index: number) => string, recordedAt?: string): DeliveryRevision[] =>
		values.map((value, sourceIndex) => ({ role, value, sourceIndex, evidence: role === "configured" ? declared(storageApp, field(sourceIndex)) : report(storageApp, field(sourceIndex), recordedAt) }));
	const storage: Partial<DeliveryTrace> = {
		state: "held",
		summary: `Application platform-storage last applied 0.0.30. 0.0.31 is available. ${storageMessage}.`,
		controllers: [controller("argo", storageApp, "local-path-storage", {
			state: "held",
			sources: [
				{ label: "https://charts.example.test/storage (chart local-path-provisioner)" },
				{ label: "https://git.example.test/platform/values.git (values only)" },
			],
			revisions: [
				...storageRevision("configured", ["0.0.x", "main"], (index) => `spec.sources[${index}].targetRevision`),
				...storageRevision("available", ["0.0.31", PENDING], (index) => `status.sync.revisions[${index}]`, now),
				...storageRevision("applied", ["0.0.30", APPLIED], (index) => `status.history[2].revisions[${index}]`, RECORDED),
			],
			statuses: [
				...argoStatuses(storageApp, "OutOfSync"),
				{
					label: "Condition",
					value: "RepeatedResourceWarning",
					message: "Resource /ConfigMap/local-path-storage/local-path-config appeared 2 times among application resources.",
					evidence: report(storageApp, "status.conditions[0]", RECORDED),
				},
				{
					label: "Condition",
					value: "SharedResourceWarning",
					message: "StorageClass/local-path is part of applications argocd/platform-storage and platform-cilium",
					evidence: report(storageApp, "status.conditions[1]", RECORDED),
				},
			],
			blockers: [{ kind: "manualSync", intentional: true, message: storageMessage, evidence: [declared(storageApp, "spec.syncPolicy.automated")], inspect: storageApp }],
			gaps: [{
				reason: "notReported",
				message: "Argo CD reports 1 object rendered more than once. The last source that renders an object takes precedence, but Argo CD does not report which sources render it.",
				object: storageApp,
			}],
			lineage: {
				parents: [],
				sourceRoles: [
					{ sourceIndex: 0, renders: true, valuesFrom: [{ file: "$values/storage/production.yaml", sourceIndex: 1, evidence: declared(storageApp, "spec.sources[0].helm.valueFiles[0]") }] },
					{ sourceIndex: 1, renders: false, reference: "values", valuesFrom: [] },
				],
			},
		})],
	};

	const replaced = (object: DeliveryObjectRef): Partial<DeliveryTrace> => ({
		identity: "replaced",
		summary: `${object.kind} ${object.name} was replaced. Reopen it to trace the new object.`,
		gaps: [{ reason: "missing", message: `The ${object.kind} you opened was replaced. ${object.name} now names a different object.`, object }],
	});

	const todo = ref("apps/v1", "Deployment", "todo", "todo-web");
	const todoPod = ref("v1", "Pod", "todo", "todo-web-54b7f7bdbc-5g7dz", "mock-todo-web-pod");
	const unclaimed: Partial<DeliveryTrace> = {
		summary: "Deployment todo-web runs example/web:1.4.0. No Argo CD or Flux claim was found on it.",
		workloads: [workload(todo, ["example/web:1.4.0"], "complete", [pod(todoPod, true, { name: "web", image: "example/web:1.4.0", imageId: `example/web@${digest("77aa01bc")}`, ready: true })])],
	};
	const chart = ref(SOURCE_API, "HelmChart", "flux-system", "flux-system-metrics-gateway");
	const charts = ref(SOURCE_API, "HelmRepository", "flux-system", "platform-charts");
	const suspendedMessage = "HelmRelease flux-system/metrics-gateway is suspended";
	const helm: Partial<DeliveryTrace> = {
		state: "delivered",
		summary: `Deployment metrics-gateway runs ${gatewayImage}. HelmRelease metrics-gateway last applied 1.4.2. ${suspendedMessage}.`,
		controllers: [controller("flux", release, "platform", {
			// A suspended release with nothing newer to wait for still names its suspension.
			statuses: [
				{ label: "Ready", value: "True", message: "UpgradeSucceeded: Helm upgrade succeeded", evidence: report(release, "status.conditions[Ready]", RECORDED) },
				suspended(release, "True"),
			],
			blockers: [{ kind: "suspended", intentional: true, message: suspendedMessage, evidence: [declared(release, "spec.suspend")], inspect: release }],
			sources: [
				{ label: "metrics-gateway", object: chart },
				{ label: "https://charts.example.test/platform", object: charts },
			],
			revisions: [
				{ role: "configured", value: "1.4.x", sourceIndex: 0, evidence: declared(chart, "spec.version") },
				{ role: "available", value: "1.4.2", sourceIndex: 0, evidence: report(chart, "status.artifact.revision", RECORDED) },
				{ role: "attempted", value: "1.4.2", sourceIndex: 0, evidence: report(release, "status.lastAttemptedRevision") },
				{ role: "applied", value: "1.4.2", sourceIndex: 0, evidence: report(release, "status.history[0].chartVersion", RECORDED) },
			],
			managedBy: [claim("flux", platform, release, FLUX_NAME)],
			managedWorkloads: [gateway],
		})],
		workloads: [gatewayWorkload],
	};

	const ledgerApp = ref(ARGO_API, "Application", "argocd", "tenant-ledger");
	const ledger = ref("apps/v1", "StatefulSet", "tenant-ledger", "ledger");
	const ledgerPod = ref("v1", "Pod", "tenant-ledger", "ledger-0");
	const ledgerImage = "example/ledger:3.1.0";
	const ledgerMessage = "StatefulSet ledger did not roll out: container app in Pod ledger-0 reports CrashLoopBackOff";
	const ledgerFailed: Partial<DeliveryTrace> = {
		state: "failed",
		summary: `StatefulSet ledger runs ${ledgerImage}. Application tenant-ledger last applied 3f2a9c1. ${ledgerMessage}.`,
		claims: [claim("argo", ledgerApp, ledger, TRACKING_ID)],
		controllers: [controller("argo", ledgerApp, "tenant-ledger", {
			state: "failed",
			sources: [{ label: "https://git.example.test/platform/fleet.git", path: "apps/tenant-ledger" }],
			revisions: argoRevisions(ledgerApp, APPLIED),
			statuses: argoStatuses(ledgerApp, "Synced", "Degraded"),
			blockers: [{ kind: "rollout", intentional: false, message: ledgerMessage, evidence: [live(ledgerPod, "status.containerStatuses[app].state")], inspect: ledger }],
			managedWorkloads: [ledger],
		})],
		workloads: [workload(ledger, [ledgerImage], "failed", [pod(ledgerPod, false, { name: "app", image: ledgerImage, ready: false, reason: "CrashLoopBackOff" })])],
	};

	// The other listed Applications have nothing pending. A controller never reads as unclaimed.
	const settled = ["root-application", "platform-argocd", "platform-cilium", "tenant-ledger"].map((name): [string, Partial<DeliveryTrace>] => {
		const app = ref(ARGO_API, "Application", "argocd", name);
		return [`Application/argocd/${name}`, {
			state: "delivered",
			summary: `Application ${name} last applied 3f2a9c1.`,
			controllers: [controller("argo", app, "argocd", {
				sources: [{ label: "https://git.example.test/platform/fleet.git", path: `apps/${name}` }],
				revisions: argoRevisions(app, APPLIED),
				statuses: argoStatuses(app, "Synced"),
			})],
		}];
	});

	return new Map<string, Partial<DeliveryTrace>>([
		...settled,
		["StatefulSet/tenant-ledger/ledger", ledgerFailed],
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
		["Application/argocd/platform-storage", storage],
		["Deployment/todo/todo-web", unclaimed],
		[`Pod/todo/${todoPod.name}`, { ...unclaimed, ownerChain: [todo] }],
		["ReplicaSet/operations/operations-7f468cd8b8", replaced(ref("apps/v1", "ReplicaSet", "operations", "operations-7f468cd8b8", "mock-uid-operations-rs-recreated"))],
		["Pod/payments/checkout-worker-6bfbd7d5dd-9qj2f", replaced(ref("v1", "Pod", "payments", "checkout-worker-6bfbd7d5dd-9qj2f", "mock-uid-checkout-worker-recreated"))],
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
	const key = `${kind}/${namespace}/${name}`;
	const scripted = uid && liveUid && uid !== liveUid
		? replacedTrace({ cluster: clusterContext, apiVersion, kind, namespace, name, uid: liveUid })
		: comparedTrace(clusterContext, key) ?? (clusterContext === "mock-dev" ? traces(clusterContext).get(key) : undefined);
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
	gitOpsObject(ARGO_API, "AppProject", "appprojects", "argocd", "default", "Active", "mock-uid-project-default"),
	gitOpsObject(ARGO_API, "ApplicationSet", "applicationsets", "argocd", "tenants", "Ready", "mock-uid-tenants"),
	gitOpsObject(ARGO_API, "ApplicationSet", "applicationsets", "argocd", "tenant-previews", "Ready", "mock-uid-tenant-previews"),
	gitOpsObject(KUSTOMIZE_API, "Kustomization", "kustomizations", "flux-system", "infrastructure", "False", "mock-uid-infrastructure"),
	gitOpsObject(KUSTOMIZE_API, "Kustomization", "kustomizations", "flux-system", "operations", "True"),
	gitOpsObject(SOURCE_API, "GitRepository", "gitrepositories", "flux-system", "platform", "True"),
	gitOpsObject(SOURCE_API, "HelmChart", "helmcharts", "flux-system", "flux-system-metrics-gateway", "True"),
	gitOpsObject(SOURCE_API, "HelmRepository", "helmrepositories", "flux-system", "platform-charts", "True"),
	...([
		["payments", "payments-api-7d9c9b7f8d", "mock-uid-payments-rs"],
		["platform", "metrics-gateway-9f6d4f7c9", "mock-uid-metrics-gateway-rs"],
		["operations", "operations-7f468cd8b8", "mock-uid-operations-rs-recreated"],
		["operations", "operations-5c9d7b6f44", "mock-uid-operations-5c9d7b6f44-replicaset"],
	] as const).map(([namespace, name, uid]) => res("ReplicaSet", name, namespace, "healthy", "1/1", "Ready", 0, "none", { apiVersion: "apps/v1", uid })),
];

export function deliveryObject(cluster: string | undefined, kind: string | undefined, namespace: string | null | undefined, name: string | undefined): ResourceSummary | undefined {
	const row = deliveryObjects.find((object) => object.kind === kind && object.namespace === namespace && object.name === name);
	if (row) return { ...row, cluster: cluster ?? row.cluster };
	return comparedDeliveryObjects.find((object) => object.cluster === cluster && object.kind === kind && object.namespace === namespace && object.name === name);
}
