import type { DeliveryObjectRef } from "./delivery-types";
import type { FleetAddOn, FleetApi, FleetApiReport, FleetContextReport, FleetCoverage, FleetCoverageState, FleetGap, FleetOwner } from "./fleet-types";
import type { MockArgs, MockHandler } from "./tauri-dev-mock-contract";
import { now } from "./tauri-dev-mock-data";
import type { AppError } from "./types";

// Fleet comparison, API compatibility and certificate expiry (ADR 0055), for
// `e2e/parity/scenarios/fleet.json`. Texts read as `commands/fleet` writes them.

export const FLEET_STATES = [
	/** Every context answers. docker-desktop runs an older Kubernetes that serves other API versions. */
	"base",
	/** docker-desktop does not answer. */
	"offline",
	/** admin@solid-k8s denies the lists of the whole context, Nodes and the namespace payments. */
	"denied-namespace",
	/** Every context denies the TLS Secret list. */
	"denied-tls",
] as const;
export type FleetMockState = (typeof FLEET_STATES)[number];

let state: FleetMockState = "base";
export function configureFleet(next: FleetMockState): void { state = next; }

const DEV = "mock-dev";
const SOLID = "admin@solid-k8s";
const DOCKER = "docker-desktop";
export const FLEET_CONTEXTS = [DEV, SOLID, DOCKER] as const;

type Ref = Omit<DeliveryObjectRef, "cluster">;
const at = (cluster: string, ref: Ref): DeliveryObjectRef => ({ cluster, ...ref });
const worker: Ref = { apiVersion: "apps/v1", kind: "Deployment", namespace: "payments", name: "checkout-worker", uid: "mock-checkout-worker" };
const shop: FleetOwner = { kind: "Application", name: "shop" };
const traefikChart: FleetOwner = { kind: "Helm release", namespace: "traefik", name: "traefik" };

function addOn(cluster: string, id: string, name: string, namespace: string, version: string, owner?: FleetOwner, kind = "Deployment"): FleetAddOn {
	return {
		id, name, version, versionSource: "imageTag",
		workload: {
			object: at(cluster, { apiVersion: "apps/v1", kind, namespace, name: id, uid: `mock-uid-${cluster}-${id}` }),
			...(owner && { owner }), available: 1, desired: 1, state: "available",
		},
	};
}

const covered = (area: FleetCoverage["area"], known?: number, areaState: FleetCoverageState = "complete"): FleetCoverage =>
	({ area, state: areaState, ...(known !== undefined && { known }) });
const denied = (area: FleetGap["area"], permission: string, namespace?: string): FleetGap => ({
	area, permission, reason: "denied", ...(namespace && { namespace }),
	message: `Kubernetes denied ${permission} ${namespace ? `in ${namespace}` : "in all namespaces"}.`,
});

/** In `denied-namespace`, mock-dev runs two versions and admin@solid-k8s shows only one of them. */
const ingress = (cluster: string, versions: string[]) => (state === "denied-namespace"
	? versions.map((version) => addOn(cluster, "ingress-nginx", "ingress-nginx", "ingress-nginx", version)) : []);

function dev(): FleetContextReport {
	return {
		cluster: DEV, readAt: now, version: { gitVersion: "v1.34.2", minor: "1.34" },
		workloads: { available: 17, unavailable: 1, scaledToZero: 1, unknown: 0 },
		addOns: [
			addOn(DEV, "cert-manager", "cert-manager", "cert-manager", "v1.18.2"),
			addOn(DEV, "coredns", "CoreDNS", "kube-system", "v1.12.1"),
			...ingress(DEV, ["v1.12.4", "v1.13.0"]),
			addOn(DEV, "traefik", "Traefik", "traefik", "v3.5.0", traefikChart),
		],
		nodes: {
			total: 1, ready: 1, cordoned: 0, underPressure: 0, kubeletVersions: [{ version: "v1.34.2", count: 1 }],
			resources: [
				{ resource: "cpu", allocatable: "8", requested: "3500m", requestedPercent: 43 },
				{ resource: "memory", allocatable: "16Gi", requested: "9Gi", requestedPercent: 56 },
			],
		},
		certificates: [
			{
				source: "certManager", object: at(DEV, { apiVersion: "cert-manager.io/v1", kind: "Certificate", namespace: "payments", name: "payments-api", uid: "mock-uid-certificate-payments-api" }),
				owner: shop, notAfter: "2026-07-08T10:00:00Z", daysLeft: 9, state: "expiring",
			},
			{
				source: "caBundle", object: at(DEV, { apiVersion: "admissionregistration.k8s.io/v1", kind: "ValidatingWebhookConfiguration", name: "cert-manager-webhook", uid: "mock-uid-webhook" }),
				notAfter: "2027-05-24T08:00:00Z", daysLeft: 328, state: "valid",
			},
		],
		findings: [
			{ kind: "workloadUnavailable", severity: "warning", object: at(DEV, worker), owner: shop, message: "1 of 2 replicas are available." },
			{
				kind: "certificateExpiring", severity: "warning", owner: shop, message: "The certificate ends in 9 days.",
				object: at(DEV, { apiVersion: "cert-manager.io/v1", kind: "Certificate", namespace: "payments", name: "payments-api", uid: "mock-uid-certificate-payments-api" }),
			},
		],
		findingsOmitted: 0, certificatesOmitted: 0,
		coverage: [covered("version", 1), covered("workloads", 19), covered("nodes", 1), covered("requests", 24), covered("certificates", 1), covered("caBundles", 1), covered("tlsSecrets", undefined, "notRequested")],
		gaps: [],
	};
}

function solid(): FleetContextReport {
	const report: FleetContextReport = {
		...dev(), cluster: SOLID, version: { gitVersion: "v1.33.6", minor: "1.33" },
		workloads: { available: 19, unavailable: 1, scaledToZero: 0, unknown: 0 },
		addOns: [
			addOn(SOLID, "cert-manager", "cert-manager", "cert-manager", "v1.16.1"),
			addOn(SOLID, "cilium", "Cilium", "kube-system", "v1.18.3", undefined, "DaemonSet"),
			addOn(SOLID, "coredns", "CoreDNS", "kube-system", "v1.12.1"),
			...ingress(SOLID, ["v1.13.0"]),
		],
		nodes: {
			total: 3, ready: 2, cordoned: 1, underPressure: 1, kubeletVersions: [{ version: "v1.33.6", count: 2 }, { version: "v1.32.9", count: 1 }],
			resources: [
				{ resource: "cpu", allocatable: "24", requested: "21600m", requestedPercent: 90 },
				{ resource: "memory", allocatable: "96Gi", requested: "60Gi", requestedPercent: 62 },
			],
		},
		certificates: [{
			source: "certManager", object: at(SOLID, { apiVersion: "cert-manager.io/v1", kind: "Certificate", namespace: "platform", name: "edge-relay", uid: "mock-uid-certificate-edge-relay" }),
			notAfter: "2026-06-27T10:00:00Z", daysLeft: -2, state: "expired",
		}],
		findings: [
			{
				kind: "certificateExpired", severity: "critical", message: "The certificate ended 2 days ago.",
				object: at(SOLID, { apiVersion: "cert-manager.io/v1", kind: "Certificate", namespace: "platform", name: "edge-relay", uid: "mock-uid-certificate-edge-relay" }),
			},
			{ kind: "nodeNotReady", severity: "critical", object: at(SOLID, { apiVersion: "v1", kind: "Node", name: "worker-2", uid: "mock-uid-worker-2" }), message: "The Node is not ready." },
			{ kind: "workloadUnavailable", severity: "critical", object: at(SOLID, worker), owner: shop, message: "0 of 2 replicas are available." },
			{ kind: "nodePressure", severity: "warning", object: at(SOLID, { apiVersion: "v1", kind: "Node", name: "worker-1", uid: "mock-uid-worker-1" }), message: "The Node reports memory pressure." },
		],
		coverage: [covered("version", 1), covered("workloads", 20), covered("nodes", 3), covered("requests", 61), covered("certificates", 1), covered("caBundles", 0), covered("tlsSecrets", undefined, "notRequested")],
	};
	if (state !== "denied-namespace") return report;
	const { nodes: _nodes, ...readable } = report;
	return {
		...readable,
		workloads: { available: 12, unavailable: 0, scaledToZero: 0, unknown: 0 },
		// Cilium is a DaemonSet of kube-system, which the user may not list.
		addOns: report.addOns.filter((entry) => entry.id !== "cilium"),
		findings: report.findings.filter((finding) => finding.kind === "certificateExpired"),
		coverage: [covered("version", 1), covered("workloads", 12, "partial"), covered("nodes", undefined, "unavailable"), covered("requests", undefined, "unavailable"), covered("certificates", 1), covered("caBundles", 0), covered("tlsSecrets", undefined, "notRequested")],
		gaps: [
			denied("workloads", "list deployments.apps"),
			denied("workloads", "list deployments.apps", "payments"),
			{ area: "nodes", permission: "list nodes", reason: "denied", message: "Kubernetes denied list nodes." },
			denied("requests", "list pods"),
		],
	};
}

function docker(): FleetContextReport {
	return {
		...dev(), cluster: DOCKER, version: { gitVersion: "v1.31.4", minor: "1.31" },
		workloads: { available: 2, unavailable: 0, scaledToZero: 0, unknown: 0 },
		addOns: [
			addOn(DOCKER, "coredns", "CoreDNS", "kube-system", "v1.11.3"),
			{ ...addOn(DOCKER, "ingress-nginx", "ingress-nginx", "ingress-nginx", ""), version: undefined, versionSource: "digestOnly" },
		],
		nodes: {
			total: 1, ready: 1, cordoned: 0, underPressure: 0, kubeletVersions: [{ version: "v1.31.4", count: 1 }],
			resources: [
				{ resource: "cpu", allocatable: "4", requested: "950m", requestedPercent: 23 },
				{ resource: "memory", allocatable: "8Gi", requested: "390Mi", requestedPercent: 4 },
			],
		},
		certificates: [], findings: [],
		coverage: [covered("version", 1), covered("workloads", 2), covered("nodes", 1), covered("requests", 9), covered("certificates", undefined, "notInstalled"), covered("caBundles", 0), covered("tlsSecrets", undefined, "notRequested")],
	};
}

function withTlsSecrets(report: FleetContextReport): FleetContextReport {
	const others = report.coverage.filter(({ area }) => area !== "tlsSecrets");
	if (state === "denied-tls") {
		return { ...report, coverage: [...others, covered("tlsSecrets", undefined, "unavailable")], gaps: [...report.gaps, denied("tlsSecrets", "list secrets")] };
	}
	if (report.cluster !== DEV) return { ...report, coverage: [...others, covered("tlsSecrets", 0)] };
	return {
		...report,
		certificates: [...report.certificates.slice(0, 1), {
			source: "tlsSecret", object: at(DEV, { apiVersion: "v1", kind: "Secret", namespace: "todo", name: "todo-web-tls", uid: "mock-uid-todo-web-tls" }),
			notAfter: "2026-10-01T00:00:00Z", daysLeft: 93, state: "valid",
		}, ...report.certificates.slice(1)],
		coverage: [...others, covered("tlsSecrets", 1)],
	};
}

const unreachable = (cluster: string): AppError => ({ kind: "network", message: `The API server of ${cluster} did not answer.` });

export function fleetContextMock(cluster: string, includeTlsSecrets: boolean): FleetContextReport {
	if (cluster === DOCKER && state === "offline") throw unreachable(cluster);
	const report = cluster === SOLID ? solid() : cluster === DOCKER ? docker() : { ...dev(), cluster };
	return includeTlsSecrets ? withTlsSecrets(report) : report;
}

const flowControl = (kind: string, evidence: FleetApi["evidence"]): FleetApi => ({
	apiVersion: "flowcontrol.apiserver.k8s.io/v1beta3", kind, change: "removed", deprecatedIn: "1.29", removedIn: "1.32",
	replacement: "flowcontrol.apiserver.k8s.io/v1", served: "served", kindInstalled: true,
	storedObjects: kind === "FlowSchema" ? 13 : 8, objectsComplete: true, evidence, evidenceObjects: evidence.length,
});
const budget = (cluster: string, denies: boolean): FleetApi => ({
	apiVersion: "policy/v1beta1", kind: "PodDisruptionBudget", change: "removed", deprecatedIn: "1.21", removedIn: "1.25",
	replacement: "policy/v1", served: "notServed", kindInstalled: true, storedObjects: 1, objectsComplete: !denies,
	evidence: [{
		basis: "lastApplied", owner: shop,
		object: at(cluster, { apiVersion: "policy/v1", kind: "PodDisruptionBudget", namespace: "payments", name: "protect-api", uid: "mock-payments-pdb" }),
	}],
	evidenceObjects: 1,
});

/** The target when none is asked for: the minor version after the context's own. */
const NEXT = new Map([[DEV, "1.35"], [SOLID, "1.34"], [DOCKER, "1.32"]]);

export function fleetApiMock(cluster: string, targetVersion?: string): FleetApiReport {
	if (cluster === DOCKER && state === "offline") throw unreachable(cluster);
	const target = targetVersion ?? NEXT.get(cluster) ?? "1.35";
	if (!/^1\.\d+$/.test(target)) throw { kind: "validation", message: "Enter a Kubernetes minor version, such as 1.35." };
	const reachesRemoval = Number(target.slice(2)) >= 32;
	const operator: FleetApi["evidence"] = [{
		basis: "managedFields", manager: "traffic-operator", recordedAt: "2026-03-02T08:00:00Z",
		object: at(DOCKER, { apiVersion: "flowcontrol.apiserver.k8s.io/v1", kind: "FlowSchema", name: "traffic-operator", uid: "mock-uid-flow-schema" }),
	}];
	const { version } = cluster === SOLID ? solid() : cluster === DOCKER ? docker() : dev();
	const deniesNamespace = cluster === SOLID && state === "denied-namespace";
	const old = [flowControl("FlowSchema", operator), flowControl("PriorityLevelConfiguration", [])];
	const apis = cluster === DOCKER ? old.map((api) => (reachesRemoval ? api : { ...api, change: "deprecated" as const }))
		: cluster === DEV ? [budget(DEV, false)] : [];
	return {
		cluster, readAt: now, currentVersion: version, targetVersion: target, tableVersion: "1.38", apis,
		coverage: [covered("apis", 58), covered("apiObjects", apis.reduce((sum, api) => sum + (api.storedObjects ?? 0), 0), deniesNamespace ? "partial" : "complete")],
		gaps: deniesNamespace ? [denied("apiObjects", "list poddisruptionbudgets.policy", "payments")] : [],
	};
}

interface FleetArgs extends MockArgs {
	includeTlsSecrets?: boolean;
	targetVersion?: string;
}

export const fleetHandlers = {
	get_fleet_context: (args: FleetArgs) => fleetContextMock(args.clusterContext ?? DEV, args.includeTlsSecrets === true),
	get_fleet_api_compatibility: (args: FleetArgs) => fleetApiMock(args.clusterContext ?? DEV, args.targetVersion),
} satisfies Record<string, MockHandler>;
