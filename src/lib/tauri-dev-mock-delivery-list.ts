// The GitOps lists of the workspace contexts other than mock-dev, and the delivery facts of every
// mocked list row. mock-dev keeps the rows other scenarios count.
import type { DeliveryListFacts } from "./delivery-list-types";
import type { HealthAssessment } from "./health-types";
import type { MockArgs, MockHandler } from "./tauri-dev-mock-contract";
import { mockHealthAssessment } from "./tauri-dev-mock-data";
import { argoApps, fluxHelmKind, fluxKind } from "./tauri-dev-mock-gitops-data";
import { gitOpsSelectionResource } from "./gitops-resource";
import type { ArgoApplicationSummary, FluxResourceKind, FluxResourceSummary, ResourceSummary, VersionedList } from "./types";

export const DELIVERY_LIST_MODES = ["base", "refresh-fails", "many"] as const;
let mode: (typeof DELIVERY_LIST_MODES)[number] = "base";
export function configureDeliveryList(next: typeof mode) { mode = next; }

const SOLID = "admin@solid-k8s";
const DENIED = "docker-desktop";

// Argo CD's sync status, health and project are in the row itself, as the backend sends them.
const synced: DeliveryListFacts = {
	problem: "noneReported",
	reason: "Argo CD last reported the available revision synced. Live Pods were not read.",
	readiness: "Succeeded",
	suspension: "On",
	freshness: "No newer spec seen",
	reportedAt: "2026-06-29T09:29:00Z",
};
const reconciled: DeliveryListFacts = {
	problem: "noneReported",
	reason: "Flux last reported Ready. Whether its source has a newer revision is in the delivery trace. Live Pods were not read.",
	sync: "Attempted and applied revisions match",
	readiness: "Ready",
	suspension: "Not suspended",
	freshness: "Latest spec reconciled",
	workloadHealth: "Not reported",
};

function application(name: string, project: string, facts: Partial<DeliveryListFacts>, uid = `mock-uid-solid-${name}`): ArgoApplicationSummary {
	const base = argoApps.find((app) => app.name === name) ?? { ...argoApps[0], name };
	const { sync: syncStatus = "Synced", workloadHealth: healthStatus = "Healthy", ...delivery } = { ...synced, ...facts };
	return {
		...base, cluster: SOLID, project, uid, syncStatus, healthStatus, delivery,
		healthAssessment: mockHealthAssessment(healthStatus === "Healthy" ? "healthy" : "degraded", healthStatus, "argoHealth"),
	};
}
/** A suspended object's Ready condition is the last one Flux reported, so it classifies nothing. */
function suspendedAssessment(readyStatus: string): HealthAssessment {
	const reason = "Suspended, so Flux is not reconciling it and its conditions are the last it reported";
	return {
		state: "unknown", completeness: "complete", winningSources: ["kubernetes"], reasons: [reason],
		evidence: [
			{ source: "kubernetes", raw: readyStatus, state: readyStatus === "True" ? "healthy" : "degraded", current: false, reason: `Flux Ready condition is ${readyStatus}` },
			{ source: "kubernetes", raw: { suspend: true }, state: "unknown", current: true, reason },
		],
	};
}
function fluxObject(resourceKind: FluxResourceKind, name: string, readyStatus: string, facts: Partial<DeliveryListFacts>): FluxResourceSummary {
	return {
		cluster: SOLID, name, namespace: "flux-system", age: "12d", resourceKind, inventory: [], readyStatus,
		healthAssessment: facts.suspension === "Suspended"
			? suspendedAssessment(readyStatus)
			: mockHealthAssessment(readyStatus === "True" ? "healthy" : "degraded", readyStatus),
		uid: `mock-uid-solid-${name}`, delivery: { ...reconciled, ...facts },
	};
}

const solidApplications = [
	application("tenant-catalog", "e2e-tenants", {
		problem: "held",
		reason: "Argo CD reports that a sync window stops the running sync",
		sync: "OutOfSync",
		readiness: "Running",
	}),
	application("checkout", "e2e-tenants", {
		problem: "unverified",
		reason: "OutOfSync with automated sync on. The list does not show whether a sync window holds it. Open it for the delivery trace.",
		sync: "OutOfSync",
	}),
	application("edge-relay", "e2e-platform", {
		problem: "failed",
		reason: "The available revision is synced, but Argo CD reports its workloads Degraded",
		workloadHealth: "Degraded",
	}),
];
/** The Applications the current mode lists. */
const listedApplications = () => mode !== "many" ? solidApplications : [
	...solidApplications,
	...Array.from({ length: 600 }, (_, index) => application(`generated-${String(index).padStart(3, "0")}`, "e2e-tenants", {})),
];
const solidFlux = [
	fluxObject(fluxKind, "apps", "False", {
		problem: "blocked",
		reason: "It waits for a dependency: DependencyNotReady: dependency 'flux-system/databases' is not ready",
		readiness: "Not ready: DependencyNotReady",
		owner: { kind: "Kustomization", namespace: "flux-system", name: "flux-system" },
	}),
	fluxObject(fluxKind, "databases", "True", {
		problem: "held",
		reason: "Kustomization flux-system/databases is suspended. Last attempted revision: main@sha1:82ca371. Its last report: ReconciliationSucceeded: Applied revision: main@sha1:82ca371",
		suspension: "Suspended",
		owner: { kind: "Kustomization", namespace: "flux-system", name: "flux-system" },
	}),
	fluxObject(fluxHelmKind, "metrics-gateway", "True", {}),
];

/** The facts of a mock-dev row, from the statuses its summary already mocks. */
function primaryApplication(app: ArgoApplicationSummary): ArgoApplicationSummary {
	const degraded = app.healthStatus === "Degraded";
	return {
		...app,
		uid: `mock-uid-${app.namespace}-${app.name}`,
		delivery: degraded
			? { ...synced, problem: "unverified", reason: "OutOfSync with automated sync on. The list does not show whether a sync window holds it. Open it for the delivery trace." }
			: synced,
	};
}
function primaryFlux(row: FluxResourceSummary): FluxResourceSummary {
	if (row.resourceKind.kind !== "Kustomization" && row.resourceKind.kind !== "HelmRelease") return row;
	const uid = `mock-uid-${row.resourceKind.kind.toLowerCase()}-${row.name}`;
	return {
		...row,
		uid,
		delivery: row.readyStatus === "True"
			? reconciled
			: { ...reconciled, problem: "failed", reason: `ReconciliationFailed: ${row.message}`, sync: "Last attempt not applied", readiness: "Not ready: ReconciliationFailed" },
	};
}

const forbidden = (resource: string) => ({ kind: "forbidden", message: `${resource} is forbidden: User "viewer" cannot list resource at the cluster scope` });

interface ListHandlers {
	detect_argocd: MockHandler;
	list_argocd_applications: (args: MockArgs) => VersionedList<ArgoApplicationSummary>;
	detect_flux: MockHandler;
	list_flux_resources: (args: MockArgs) => VersionedList<FluxResourceSummary>;
}

/** Answers the other contexts and adds facts to mock-dev's rows. */
export function deliveryListHandlers(primary: ListHandlers): ListHandlers {
	const listed = <T>(items: T[]) => ({ items, resourceVersion: "1" });
	const withItems = <T>(list: VersionedList<T>, map: (item: T) => T) => ({ ...list, items: list.items.map(map) });
	return {
		detect_argocd: (args) => args.clusterContext === SOLID || args.clusterContext === DENIED ? true : primary.detect_argocd(args),
		detect_flux: (args) => {
			if (args.clusterContext === SOLID) return { detected: true, kinds: [fluxKind, fluxHelmKind], missingKinds: [] };
			if (args.clusterContext === DENIED) return { detected: false, kinds: [], missingKinds: [] };
			return primary.detect_flux(args);
		},
		list_argocd_applications: (args) => {
			if (args.clusterContext === DENIED) throw forbidden("applications.argoproj.io");
			if (args.clusterContext !== SOLID) return withItems(primary.list_argocd_applications(args), primaryApplication);
			if (mode === "refresh-fails") throw forbidden("applications.argoproj.io");
			return listed(listedApplications());
		},
		list_flux_resources: (args) => args.clusterContext === SOLID
			? listed(solidFlux.filter((row) => row.resourceKind.kind === args.resourceKind?.kind))
			: withItems(primary.list_flux_resources(args), primaryFlux),
	};
}

/** The live object behind a row of another context. `checkout` was recreated after it was listed. */
export function deliveryListObject(args: MockArgs): ResourceSummary | undefined {
	if (args.clusterContext !== SOLID) return undefined;
	const kind = args.kind ?? args.resourceKind?.kind;
	const matches = (row: { name: string; namespace: string | null }) => row.name === args.name && row.namespace === args.namespace;
	const app = kind === "Application" ? listedApplications().find(matches) : undefined;
	if (app) return { ...gitOpsSelectionResource({ type: "argoApp", item: app }), uid: app.name === "checkout" ? `${app.uid}-recreated` : app.uid ?? undefined };
	const flux = solidFlux.find((row) => row.resourceKind.kind === kind && matches(row));
	return flux && { ...gitOpsSelectionResource({ type: "flux", item: flux }), uid: flux.uid };
}
