import type { GatewayCondition, GatewayInspection, GatewayTarget } from "./gateway-inspection";
import type { MockArgs } from "./tauri-dev-mock-contract";
import { mockHealthAssessment, now, res } from "./tauri-dev-mock-data";
import { gatewayApiScripted } from "./tauri-dev-mock-shell";
import type { DiscoveredResourceKind, ResourceSummary } from "./types";

const group = "gateway.networking.k8s.io";
const apiVersion = `${group}/v1`;
const kind = (name: string, plural: string, namespaced = true): DiscoveredResourceKind =>
	({ group, version: "v1", apiVersion, kind: name, plural, shortNames: [], namespaced });
const gatewayKind = kind("Gateway", "gateways");
const classKind = kind("GatewayClass", "gatewayclasses", false);
const routeKind = kind("HTTPRoute", "httproutes");
const builtin = (name: string, plural: string): DiscoveredResourceKind =>
	({ group: "", version: "v1", apiVersion: "v1", kind: name, plural, shortNames: [], namespaced: true });

const row = ({ plural, namespaced, kind: name }: DiscoveredResourceKind, object: string, namespace: string | null, uid: string): ResourceSummary =>
	res(name, object, namespace, "unknown", undefined, undefined, 0, "edge", {
		apiVersion, group, version: "v1", plural, namespaced, dynamic: true, uid, metrics: undefined,
		healthAssessment: mockHealthAssessment("notEvaluated", "No health assessment"),
	});

export const gatewayFixtureKinds = [gatewayKind, classKind, routeKind];
const fixtureCluster = "mock-dev";
export const gatewayFixtureRows = [
	row(gatewayKind, "public-gateway", "traefik", "mock-public-gateway"),
	row(classKind, "traefik", null, "mock-gateway-class"),
	row(routeKind, "checkout", "payments", "mock-checkout-route"),
	row(routeKind, "retired", "payments", "mock-retired-route"),
];

/** Gateway API objects exist only in the scripted phase, so other scenarios keep their counts, and only where they have evidence. */
const served = (cluster = fixtureCluster) => gatewayApiScripted() && cluster === fixtureCluster;
export const gatewayKinds = (cluster?: string) => served(cluster) ? gatewayFixtureKinds : [];
export const gatewayRows = (cluster?: string) => served(cluster) ? gatewayFixtureRows : [];

const target = (resourceKind: DiscoveredResourceKind, name: string, namespace: string | null, uid: string | null = null): GatewayTarget =>
	({ resourceKind, dynamic: resourceKind.group === group, namespace, name, uid });
const publicGateway = target(gatewayKind, "public-gateway", "traefik", "mock-public-gateway");
const gatewayClass = target(classKind, "traefik", null, "mock-gateway-class");
const paymentsApi = target(builtin("Service", "services"), "payments-api", "payments");
const grafana = target(builtin("Service", "services"), "grafana", "monitoring");
const checkoutRoute = target(routeKind, "checkout", "payments", "mock-checkout-route");

const condition = (type: string, status: string, reason: string, observedGeneration: number, generation: number, controller: string | null = null): GatewayCondition => ({
	controller, type, status, reason,
	message: status === "True" ? null : `Mock controller reported ${reason}`,
	observedGeneration, generation, freshness: observedGeneration < generation ? "stale" : "current",
});
const controller = "traefik.io/gateway-controller";
const found = "found" as const;
const parent = { group, kind: "Gateway", namespace: "traefik", name: "public-gateway", state: found };
const service = (name: string, namespace = "payments") => ({ group: "", kind: "Service", namespace, name, state: found });
const staleAccepted = condition("Accepted", "True", "Accepted", 3, 4, controller);
const rejected = condition("Accepted", "False", "NoMatchingListenerHostname", 4, 4, controller);

const identity = { cluster: fixtureCluster, installed: true, apiVersion, readAt: now };

export const gatewayInspections: GatewayInspection[] = [
	{
		...identity, kind: "HTTPRoute", namespace: "payments", name: "checkout", uid: "mock-checkout-route", generation: 4, gateway: null,
		route: {
			hostnames: ["checkout.example.com"],
			parents: [
				{
					configured: true, object: parent, sectionName: "web", port: null, conditions: [staleAccepted],
					verdict: { tone: "warning", text: "Accepted, stale status" },
					rows: [{ label: "Gateway", value: "Found" }, { label: "Listener", value: "web" }, { label: "Controller", value: controller }],
					next: [publicGateway],
				},
				{
					configured: true, object: parent, sectionName: "websecure", port: null, conditions: [rejected],
					verdict: { tone: "error", text: "Not accepted: NoMatchingListenerHostname" },
					rows: [{ label: "Gateway", value: "Found" }, { label: "Listener", value: "websecure" }, { label: "Controller", value: controller }],
					next: [publicGateway],
				},
			],
			rules: [
				{
					name: null, matches: ["PathPrefix /api · Method GET"], filters: ["RequestHeaderModifier"],
					backends: [
						{
							mirror: false, object: service("payments-api"), port: 80, weight: 1, portState: "exists", endpoints: "ready", readyEndpoints: 2, grant: "notRequired",
							verdict: { tone: "success", text: "2 ready endpoints" },
							rows: [{ label: "Service", value: "Found" }, { label: "Port", value: "80 · Exposed by the Service" }, { label: "Endpoints", value: "2 ready for this port" }, { label: "Weight", value: "1" }],
							next: [paymentsApi],
						},
						{
							mirror: false, object: { ...service("payments-ledger"), state: "missing" }, port: 80, weight: 1, portState: "unknown", endpoints: "unknown", readyEndpoints: 0, grant: "notRequired",
							verdict: { tone: "error", text: "Service not found" },
							rows: [{ label: "Service", value: "Not found" }, { label: "Port", value: "80 · Not checked" }, { label: "Endpoints", value: "Not checked" }, { label: "Weight", value: "1" }],
							next: [paymentsApi],
						},
					],
				},
				{
					name: "dashboards", matches: ["PathPrefix /grafana"], filters: [],
					backends: [{
						mirror: false, object: service("grafana", "monitoring"), port: 80, weight: 1, portState: "exists", endpoints: "noneReady", readyEndpoints: 0, grant: "unknown",
						verdict: { tone: "warning", text: "ReferenceGrant unknown" },
						rows: [{ label: "Service", value: "Found" }, { label: "Port", value: "80 · Exposed by the Service" }, { label: "Endpoints", value: "None ready for this port" }, { label: "ReferenceGrant", value: "Unknown. Permission denied" }, { label: "Weight", value: "1" }],
						next: [grafana],
					}],
				},
			],
		},
	},
	{
		...identity, kind: "Gateway", namespace: "traefik", name: "public-gateway", uid: "mock-public-gateway", generation: 2, route: null,
		gateway: {
			class: {
				object: { group, kind: "GatewayClass", namespace: null, name: "traefik", state: found },
				controllerName: controller, conditions: [condition("Accepted", "True", "Accepted", 1, 1)],
				verdict: { tone: "success", text: "Accepted" }, next: [gatewayClass],
			},
			conditions: [condition("Programmed", "True", "Programmed", 2, 2)],
			verdict: { tone: "success", text: "Programmed" },
			requestedAddresses: [], assignedAddresses: ["IPAddress 192.0.2.10"],
			listeners: [
				{
					configured: true, name: "web", attachedRoutes: 1, conditions: [condition("Programmed", "True", "Programmed", 2, 2)],
					verdict: { tone: "success", text: "Programmed" },
					rows: [{ label: "Port", value: "80 · HTTP" }, { label: "Hostname", value: "Any" }, { label: "Routes from", value: "All namespaces" }, { label: "Attached routes", value: "1 reported by the controller" }],
					next: [],
				},
				{
					configured: true, name: "websecure", attachedRoutes: 0,
					conditions: [condition("Programmed", "False", "Invalid", 2, 2), condition("ResolvedRefs", "False", "InvalidCertificateRef", 2, 2)],
					verdict: { tone: "error", text: "Not programmed: Invalid" },
					rows: [{ label: "Port", value: "443 · HTTPS" }, { label: "Hostname", value: "*.internal.example.com" }, { label: "TLS", value: "Terminate" }, { label: "Routes from", value: "All namespaces" }, { label: "Attached routes", value: "0 reported by the controller" }],
					next: [target(builtin("Secret", "secrets"), "traefik-gateway-tls", "traefik"), gatewayClass],
				},
			],
			routes: [
				{ target: checkoutRoute, sectionName: "web", port: null, conditions: [staleAccepted], verdict: { tone: "warning", text: "Accepted, stale status" } },
				{ target: checkoutRoute, sectionName: "websecure", port: null, conditions: [rejected], verdict: { tone: "error", text: "Not accepted: NoMatchingListenerHostname" } },
			],
			routeGaps: ["GRPCRoute: listing all namespaces is denied, so only traefik was checked"],
		},
	},
	{
		...identity, installed: false, apiVersion: null, kind: "HTTPRoute", namespace: "payments", name: "retired", uid: null, generation: null, route: null, gateway: null,
	},
];

export function gatewayInspectionFor({ clusterContext, kind, namespace, name }: MockArgs): GatewayInspection {
	const found = gatewayInspections.find((item) =>
		item.cluster === clusterContext && item.kind === kind && item.namespace === namespace && item.name === name
	);
	if (!found) throw { kind: "notFound", message: "No fixture Gateway inspection" };
	return found;
}
