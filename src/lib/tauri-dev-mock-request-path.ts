// Browser mocks for "Follow a request". The text is what `request_path/evaluate.rs` writes
// for the same objects.
import type { PathFinding, PathObject, PathStep, RequestPath, RequestRoute, ServicePath } from "./request-path-types";
import { mockHealthAssessment, now, res } from "./tauri-dev-mock-data";
import type { MockArgs } from "./tauri-dev-mock-contract";
import type { ResourceSummary } from "./types";

const object = (kind: string, apiVersion: string, namespace: string, name: string, extra: Partial<PathObject> = {}): PathObject =>
	({ apiVersion, kind, namespace, name, uid: null, detail: null, ...extra });
const pod = (namespace: string, name: string, extra: Partial<PathObject> = {}) => object("Pod", "v1", namespace, name, { detail: "Ready", ...extra });
const slice = (namespace: string, name: string) => object("EndpointSlice", "discovery.k8s.io/v1", namespace, name);
const step = (label: string, value: string, objects: PathObject[] = []): PathStep => ({ label, value, objects, omitted: 0 });

const clearSummary = (namespace: string, name: string) => `No break found on the path to Service ${namespace}/${name}.`;
const broken = (namespace: string, name: string) => `The path to Service ${namespace}/${name} breaks.`;

function servicePath(namespace: string, name: string, path: Partial<ServicePath>): ServicePath {
	return { service: object("Service", "v1", namespace, name), serviceType: "ClusterIP", note: null, summary: clearSummary(namespace, name), findings: [], steps: [], ...path };
}

const paymentsPods = [
	pod("payments", "payments-api-7d9c9b7f8d-k2r9p", { uid: "mock-uid-1" }),
	pod("payments", "payments-api-7d9c9b7f8d-x4m8v"),
];
const denyAll = object("NetworkPolicy", "networking.k8s.io/v1", "payments", "deny-all", { uid: "mock-payments-deny-all", detail: "Ingress, Egress" });

const grafanaPod = pod("monitoring", "grafana-5d7864bb9c-4twqz");
// A ready Pod behind a target port that it does not declare.
const grafanaPort: PathFinding = {
	code: "namedPortMissing", severity: "break", next: grafanaPod,
	message: 'Port service targets container port "web", which 1 of 1 Pod does not declare.',
};

const todoPod = pod("todo", "todo-web-54b7f7bdbc-5g7dz", { uid: "mock-todo-web-pod", detail: "release is 2026-05, not 2026-06" });

const paths = new Map<string, ServicePath>([
	["payments/payments-api", servicePath("payments", "payments-api", {
		steps: [
			step("Selector", "app=payments-api"),
			step("Pods", "2 matched, 2 ready", paymentsPods),
			step("Port http", "80/TCP to targetPort 8080: 8080 on 2 Pods. EndpointSlices publish 8080"),
			step("EndpointSlices", "1 slice", [slice("payments", "payments-api-mock")]),
			step("Endpoints", "2 ready, 2 serving, 0 terminating"),
			step("NetworkPolicies", "1 selects these Pods and may restrict traffic. Not evaluated.", [denyAll]),
		],
	})],
	["monitoring/grafana", servicePath("monitoring", "grafana", {
		summary: broken("monitoring", "grafana"),
		findings: [grafanaPort],
		steps: [
			step("Selector", "app.kubernetes.io/name=grafana"),
			step("Pods", "1 matched, 1 ready", [grafanaPod]),
			step("Port service", "80/TCP to targetPort web: missing on 1 Pod. EndpointSlices publish no port for it"),
			step("EndpointSlices", "1 slice", [slice("monitoring", "grafana-mock")]),
			step("Endpoints", "1 ready, 1 serving, 0 terminating"),
			step("NetworkPolicies", "None selects these Pods."),
		],
	})],
	["todo/todo-web", servicePath("todo", "todo-web", {
		summary: broken("todo", "todo-web"),
		findings: [{
			code: "selectorMatchesNoPod", severity: "break", next: todoPod,
			message: "Selector app.kubernetes.io/name=todo-web, release=2026-06 matches no Pod in namespace todo. The closest Pod is todo-web-54b7f7bdbc-5g7dz: release is 2026-05, not 2026-06.",
		}],
		steps: [
			step("Selector", "app.kubernetes.io/name=todo-web, release=2026-06"),
			step("Pods", "0 matched"),
			step("Port http", "80/TCP to targetPort http"),
			step("EndpointSlices", "1 slice", [slice("todo", "todo-web-mock")]),
			step("Endpoints", "0 ready, 0 serving, 0 terminating"),
		],
	})],
	["opensearch/opensearch-dashboards", servicePath("opensearch", "opensearch-dashboards", {
		summary: "No break found in the parts of the path to Service opensearch/opensearch-dashboards that could be read.",
		findings: [{
			code: "readIncomplete", severity: "unverified", next: null,
			message: "Pods could not be listed: permission denied. The selector match, readiness and target ports are unverified.",
		}],
		steps: [
			step("Selector", "app=opensearch-dashboards"),
			step("Pods", "Unverified: permission denied"),
			step("Port http", "5601/TCP to targetPort http. EndpointSlices publish 5601"),
			step("EndpointSlices", "1 slice", [slice("opensearch", "opensearch-dashboards-mock")]),
			step("Endpoints", "1 ready, 1 serving, 0 terminating"),
		],
	})],
	["platform/metrics-gateway", servicePath("platform", "metrics-gateway", {
		serviceType: "ExternalName",
		note: "Cluster DNS answers with an alias to metrics.example.com. This Service has no selector, Pods or EndpointSlices to follow.",
		summary: "Service platform/metrics-gateway is an ExternalName: there is nothing to follow inside the cluster.",
	})],
]);

/** Any other Service, as a selectorless one whose endpoints another controller manages. */
const selectorless = (namespace: string, name: string) => servicePath(namespace, name, {
	note: "No selector: Kubernetes does not choose Pods for this Service. Its endpoints are managed separately.",
	steps: [
		step("Selector", "None"),
		step("EndpointSlices", "1 slice, 1 without this Service as owner", [slice(namespace, `${name}-mock`)]),
		step("Endpoints", "1 ready, 1 serving, 0 terminating"),
	],
});

function ingressRoutes(name: string, service: ServicePath): RequestRoute[] {
	const host = `${name}.example.com`;
	const finding = service.findings[0] ?? null;
	const port = service.steps.find((item) => item.label.startsWith("Port "))?.value.split("/")[0] ?? "80";
	const routes: RequestRoute[] = [{ label: `${host}/ (Prefix)`, backend: `Service ${name} port ${port}`, service: name, finding, clear: finding ? null : service.summary }];
	if (name === "payments-api") routes.push({
		label: `${host}/refunds (Prefix)`, backend: "Service refunds-api port 80", service: "refunds-api",
		finding: { code: "backendServiceMissing", severity: "break", message: "Service refunds-api does not exist in namespace payments.", next: null },
		clear: null,
	});
	return routes;
}

const serviceFor = (namespace: string, name: string) => paths.get(`${namespace}/${name}`) ?? selectorless(namespace, name);

/** The EndpointSlice row that a mock path or the network map links to. No mock list shows it. */
export function endpointSliceRow(args: MockArgs, rows: ResourceSummary[]): ResourceSummary {
	const { name = "", namespace } = args;
	const service = rows.find((row) => row.kind === "Service" && row.namespace === namespace && `${row.name}-mock` === name);
	const steps = service ? serviceFor(service.namespace ?? "", service.name).steps : [];
	if (!service || !steps.some((item) => item.objects.some((link) => link.kind === "EndpointSlice" && link.name === name))) throw { kind: "notFound", message: `EndpointSlice ${namespace}/${name} was not found` };
	return res("EndpointSlice", name, service.namespace, "unknown", undefined, undefined, undefined, "none", {
		apiVersion: "discovery.k8s.io/v1", group: "discovery.k8s.io", version: "v1", plural: "endpointslices", namespaced: true, dynamic: true,
		cluster: service.cluster, uid: `mock-uid-endpointslice-${namespace}-${name}`, metrics: undefined,
		healthAssessment: mockHealthAssessment("notEvaluated", "No health assessment"),
		ownerRef: ownedByService(steps) ? service.name : undefined,
	});
}

/** The endpoint controller owns the slices of a Service with a selector. Another writer sets no owner. */
const ownedByService = (steps: PathStep[]) => steps.some((item) => item.label === "Selector" && item.value !== "None");

/** Addresses in a slice that are not ready. A path counts only the ready, serving and terminating ones. */
const notReady = new Map([["opensearch/opensearch-dashboards", 1]]);

/** The manifest of `endpointSliceRow`, with the Pods, port and ready count that the path states. */
export function endpointSliceDocument({ name, namespace, uid }: ResourceSummary) {
	const service = name.replace(/-mock$/, "");
	const { steps } = serviceFor(namespace ?? "", service);
	const value = (label: string) => steps.find((item) => item.label.startsWith(label))?.value ?? "";
	const pods = steps.find((item) => item.label === "Pods")?.objects ?? [];
	const port = /EndpointSlices publish (\d+)/.exec(value("Port "))?.[1];
	const ready = Number.parseInt(value("Endpoints"), 10);
	const total = ready + (notReady.get(`${namespace}/${service}`) ?? 0);
	const portName = steps.find((item) => item.label.startsWith("Port "))?.label.slice("Port ".length);
	return {
		apiVersion: "discovery.k8s.io/v1", kind: "EndpointSlice",
		metadata: {
			name, namespace, uid, labels: { "kubernetes.io/service-name": service },
			...(ownedByService(steps) && {
				ownerReferences: [{ apiVersion: "v1", kind: "Service", name: service, uid: `mock-uid-service-${namespace}-${service}`, controller: true, blockOwnerDeletion: true }],
			}),
		},
		addressType: "IPv4",
		ports: port ? [{ name: portName, port: Number(port), protocol: "TCP" }] : [],
		endpoints: Array.from({ length: total }, (_, index) => ({
			addresses: [`10.42.2.${19 + index}`], conditions: { ready: index < ready, serving: index < ready, terminating: false },
			...(pods[index] && { targetRef: { kind: "Pod", namespace, name: pods[index].name } }),
		})),
	};
}

export function requestPathMock({ clusterContext = "mock-dev", kind = "", name = "", namespace, uid }: MockArgs): RequestPath {
	if (kind !== "Service" && kind !== "Ingress") throw new Error("Only a Service or an Ingress can be followed");
	const scope = namespace ?? "";
	const service = serviceFor(scope, name);
	return {
		clusterContext, kind, namespace: scope, name, uid: uid ?? null, readAt: now,
		routes: kind === "Ingress" ? ingressRoutes(name, service) : [],
		omittedRoutes: 0, services: [service], omittedServices: 0,
	};
}
