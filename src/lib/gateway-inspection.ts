import { cancellableArg, kubeconfigArg } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";
import type { CancellableRequest, DiscoveredResourceKind, ResourceSummary } from "./types";

// Mirrors rust/crates/models/src/gateway.rs. Configured rules, controller-reported
// conditions and live lookups stay separate; none of them proves reachability.

type GatewayTone = "success" | "warning" | "error" | "neutral";
interface GatewayVerdict { tone: GatewayTone; text: string }
interface GatewayRow { label: string; value: string }

interface GatewayObject {
	group: string;
	kind: string;
	namespace: string | null;
	name: string;
	state: "found" | "missing" | "denied" | "failed" | "unsupported" | "notRead";
}

export interface GatewayTarget {
	resourceKind: DiscoveredResourceKind;
	dynamic: boolean;
	namespace: string | null;
	name: string;
	uid: string | null;
}

export interface GatewayCondition {
	controller: string | null;
	type: string;
	status: string;
	reason: string | null;
	message: string | null;
	observedGeneration: number | null;
	/** The current generation of the object that carries this condition. */
	generation: number | null;
	freshness: "current" | "stale" | "unknown";
}

interface GatewayRouteParent {
	configured: boolean;
	object: GatewayObject;
	sectionName: string | null;
	port: number | null;
	conditions: GatewayCondition[];
	verdict: GatewayVerdict;
	rows: GatewayRow[];
	next: GatewayTarget[];
}

interface GatewayBackend {
	mirror: boolean;
	object: GatewayObject;
	port: number | null;
	weight: number | null;
	portState: "exists" | "missing" | "unspecified" | "unknown";
	endpoints: "ready" | "noneReady" | "denied" | "unknown";
	readyEndpoints: number;
	grant: "notRequired" | "granted" | "notGranted" | "unknown";
	verdict: GatewayVerdict;
	rows: GatewayRow[];
	next: GatewayTarget[];
}

interface GatewayRouteRule {
	name: string | null;
	matches: string[];
	filters: string[];
	backends: GatewayBackend[];
}

interface GatewayListener {
	configured: boolean;
	name: string;
	attachedRoutes: number | null;
	conditions: GatewayCondition[];
	verdict: GatewayVerdict;
	rows: GatewayRow[];
	next: GatewayTarget[];
}

interface GatewayAttachedRoute {
	target: GatewayTarget;
	sectionName: string | null;
	port: number | null;
	conditions: GatewayCondition[];
	verdict: GatewayVerdict;
}

export interface GatewayInspection {
	cluster: string;
	kind: string;
	namespace: string;
	name: string;
	installed: boolean;
	apiVersion: string | null;
	uid: string | null;
	generation: number | null;
	readAt: string;
	route: { hostnames: string[]; parents: GatewayRouteParent[]; rules: GatewayRouteRule[] } | null;
	gateway: {
		class: {
			object: GatewayObject;
			controllerName: string | null;
			conditions: GatewayCondition[];
			verdict: GatewayVerdict;
			next: GatewayTarget[];
		};
		conditions: GatewayCondition[];
		verdict: GatewayVerdict;
		requestedAddresses: string[];
		assignedAddresses: string[];
		listeners: GatewayListener[];
		routes: GatewayAttachedRoute[];
		routeGaps: string[];
	} | null;
}

export function getGatewayInspection(
	client: TauriClient,
	clusterContext: string,
	kind: string,
	name: string,
	namespace: string,
	kubeconfigEnvVar?: string,
	cancellable?: CancellableRequest,
): Promise<GatewayInspection> {
	return client.invoke<GatewayInspection>("get_gateway_inspection", {
		clusterContext,
		kind,
		name,
		namespace,
		...kubeconfigArg(kubeconfigEnvVar),
		...cancellableArg(cancellable),
	});
}

const GATEWAY_GROUP = "gateway.networking.k8s.io";

export function isGatewayResource(resource: ResourceSummary): boolean {
	return Boolean(resource.dynamic && resource.namespace) &&
		(resource.apiVersion ?? "").startsWith(`${GATEWAY_GROUP}/`) &&
		["Gateway", "HTTPRoute", "GRPCRoute"].includes(resource.kind);
}

export interface GatewayCard {
	title: string;
	verdict: GatewayVerdict | null;
	rows: GatewayRow[];
	conditions: GatewayCondition[];
	next: GatewayTarget[];
	/** Objects of the same kind as a missing object, offered in its place. */
	similar: GatewayTarget[];
}

export interface GatewaySection {
	title: string;
	/** Where the facts in the section come from. */
	source: string;
	cards: GatewayCard[];
	notes: string[];
}

const CONFIGURED = "Configured in the spec";
const REPORTED = "Reported by the controller";

function objectName({ kind, namespace, name }: Pick<GatewayObject, "kind" | "namespace" | "name">): string {
	return `${kind} ${namespace ? `${namespace}/` : ""}${name}`;
}

export function targetName(target: GatewayTarget): string {
	return objectName({ ...target, kind: target.resourceKind.kind });
}

function listenerSuffix(section: string | null, port: number | null): string {
	return `${section ? ` · ${section}` : ""}${port === null ? "" : ` · port ${port}`}`;
}

/** What to open next. A missing object offers similar ones, which are not the object itself. */
function openTargets(object: GatewayObject, targets: GatewayTarget[]): Pick<GatewayCard, "next" | "similar"> {
	const isSimilar = (target: GatewayTarget) => object.state === "missing" && target.resourceKind.kind === object.kind;
	return { similar: targets.filter(isSimilar), next: targets.filter((target) => !isSimilar(target)) };
}

function routeSections({ hostnames, parents, rules }: NonNullable<GatewayInspection["route"]>): GatewaySection[] {
	return [
		{
			title: "Hostnames",
			source: CONFIGURED,
			cards: [],
			notes: hostnames.length ? hostnames : ["Any hostname the listener accepts"],
		},
		{
			title: "Parents",
			source: "Spec references, live lookups and controller conditions",
			cards: parents.map(({ object, sectionName, port, verdict, rows, conditions, next }) => ({
				title: `${objectName(object)}${listenerSuffix(sectionName, port)}`,
				verdict, rows, conditions, ...openTargets(object, next),
			})),
			notes: parents.length ? [] : ["No parents configured"],
		},
		...rules.map((rule, index): GatewaySection => ({
			title: rule.name ? `Rule ${index + 1} · ${rule.name}` : `Rule ${index + 1}`,
			source: "Matches from the spec, backends read from the cluster",
			cards: rule.backends.map(({ mirror, object, port, verdict, rows, next }) => ({
				title: `${mirror ? "Mirror to " : ""}${objectName(object)}${port === null ? "" : `:${port}`}`,
				verdict, rows, conditions: [], ...openTargets(object, next),
			})),
			notes: [
				...rule.matches,
				...rule.filters.map((filter) => `Filter ${filter}`),
				...(rule.backends.length ? [] : ["No backends configured"]),
			],
		})),
	];
}

function gatewaySections(detail: NonNullable<GatewayInspection["gateway"]>): GatewaySection[] {
	const gatewayClass = detail.class;
	return [
		{
			title: "Gateway status",
			source: REPORTED,
			cards: [
				{
					title: "Gateway",
					verdict: detail.verdict,
					rows: [
						{ label: "Requested", value: detail.requestedAddresses.join(", ") || "No address requested" },
						{ label: "Assigned", value: detail.assignedAddresses.join(", ") || "No address reported" },
					],
					conditions: detail.conditions,
					next: [],
					similar: [],
				},
				{
					title: objectName(gatewayClass.object),
					verdict: gatewayClass.verdict,
					rows: [{ label: "Controller", value: gatewayClass.controllerName ?? "Unknown" }],
					conditions: gatewayClass.conditions,
					...openTargets(gatewayClass.object, gatewayClass.next),
				},
			],
			notes: [],
		},
		{
			title: "Listeners",
			source: "Settings from the spec, conditions from the controller",
			cards: detail.listeners.map(({ name, verdict, rows, conditions, next }) => ({
				title: `Listener ${name}`, verdict, rows, conditions, next, similar: [],
			})),
			notes: detail.listeners.length ? [] : ["No listeners configured"],
		},
		{
			title: "Routes",
			source: "Routes whose spec names this Gateway",
			cards: detail.routes.map(({ target, sectionName, port, verdict, conditions }) => ({
				title: `${targetName(target)}${listenerSuffix(sectionName, port)}`,
				verdict, rows: [], conditions, next: [target], similar: [],
			})),
			notes: [
				...detail.routeGaps.map((gap) => `Incomplete. ${gap}`),
				...(detail.routes.length ? [] : [detail.routeGaps.length ? "None found in the lists that were read" : "No routes name this Gateway"]),
			],
		},
	];
}

export function inspectionSections({ route, gateway }: GatewayInspection): GatewaySection[] {
	if (route) return routeSections(route);
	return gateway ? gatewaySections(gateway) : [];
}

export function conditionDetail({ observedGeneration, generation, freshness, controller }: GatewayCondition): string {
	const observed = freshness === "unknown"
		? "Observed generation not reported"
		: `Generation ${observedGeneration} of ${generation}${freshness === "stale" ? " · Stale" : ""}`;
	return controller ? `${observed} · ${controller}` : observed;
}
