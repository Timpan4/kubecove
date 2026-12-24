// Where a mock path leads: the related Pods, change and time, and the paths that read
// otherwise in the second context. The text is what `request_path/` writes for the same objects.
import type { PathObject, PathRelated, PathStep, ServicePath } from "./request-path-types";

export const object = (kind: string, apiVersion: string, namespace: string, name: string, extra: Partial<PathObject> = {}): PathObject =>
	({ apiVersion, kind, namespace, name, uid: null, detail: null, ...extra });
export const pod = (namespace: string, name: string, extra: Partial<PathObject> = {}) => object("Pod", "v1", namespace, name, { detail: "Ready", ...extra });
export const slice = (namespace: string, name: string) => object("EndpointSlice", "discovery.k8s.io/v1", namespace, name);
export const step = (label: string, value: string, objects: PathObject[] = []): PathStep => ({ label, value, objects, omitted: 0 });

export function servicePath(namespace: string, name: string, path: Partial<ServicePath>): ServicePath {
	return { service: object("Service", "v1", namespace, name), serviceType: "ClusterIP", note: null, summary: `No break found on the path to Service ${namespace}/${name}.`, findings: [], steps: [], ...path };
}

/** After the first two mock log lines and before the third. */
export const PATH_READ_AT = "2026-06-29T10:00:03Z";

const related = (pods: PathObject[], rest: Partial<PathRelated>): PathRelated =>
	({ pods, omitted: 0, change: null, window: null, gaps: [], ...rest });

export const paymentsPods = [
	pod("payments", "payments-api-7d9c9b7f8d-k2r9p", { uid: "mock-uid-1" }),
	pod("payments", "payments-api-7d9c9b7f8d-x4m8v"),
];

/** The change is revision 2 of the mock revisions, five minutes after the window starts. */
export const todoRelated = (closest: PathObject) => related([closest], {
	change: { workload: object("Deployment", "apps/v1", "todo", "todo-web"), revision: "2", createdAt: "2026-06-29T10:00:00Z" },
	window: { start: "2026-06-29T09:55:00Z", end: PATH_READ_AT },
});

/** The Pod was replaced after this path was read, so its UID is another one. */
export const grafanaRelated = (listed: PathObject) => related([{ ...listed, uid: "mock-uid-grafana-before" }], {
	window: { start: "2026-06-29T09:00:00Z", end: PATH_READ_AT },
	gaps: [
		"ReplicaSet grafana-5d7864bb9c could not be read: permission denied. The rollout change is unknown.",
		"The time starts when the oldest of 1 listed Pod was created.",
	],
});

const paymentsSlice = slice("payments", "payments-api-mock");
const paymentsRelated = related(paymentsPods, {
	change: { workload: object("Deployment", "apps/v1", "payments", "payments-api"), revision: "2", createdAt: "2026-06-29T09:45:00Z" },
	window: { start: "2026-06-29T09:40:00Z", end: PATH_READ_AT },
});

/** The Services whose path reads otherwise in one context. */
export const contextPaths = new Map<string, ServicePath>([
	// The target port was changed to a number that no container declares and no slice publishes yet.
	["admin@solid-k8s/payments/payments-api", servicePath("payments", "payments-api", {
		findings: [{
			code: "portNotDeclared", severity: "warning", next: paymentsPods[0],
			message: "Port http targets 9090, which no container declares on 2 of 2 Pods. Declaring ports is optional, so the port may still be correct. KubeCove did not check what the containers listen on.",
		}, {
			code: "endpointPortDiffers", severity: "warning", next: paymentsSlice,
			message: "Port http is published on 8080 instead of 9090 for 2 ready Pods. The EndpointSlices may be behind the Service, so requests can go to the old port.",
		}],
		steps: [
			step("Selector", "app=payments-api"),
			step("Pods", "2 matched, 2 ready", paymentsPods),
			step("Port http", "80/TCP to targetPort 9090: 9090 not declared on 2 Pods. EndpointSlices publish 8080"),
			step("EndpointSlices", "1 slice", [paymentsSlice]),
			step("Endpoints", "2 ready, 2 serving, 0 terminating"),
			step("NetworkPolicies", "None selects these Pods."),
		],
		related: paymentsRelated,
	})],
	["admin@solid-k8s/cert-manager/cert-manager", servicePath("cert-manager", "cert-manager", {
		summary: "No break found in the parts of the path to Service cert-manager/cert-manager that could be read.",
		findings: [{
			code: "readIncomplete", severity: "unverified", next: null,
			message: "EndpointSlices could not be listed: permission denied. Endpoint state is unverified.",
		}, {
			code: "readIncomplete", severity: "unverified", next: null,
			message: "NetworkPolicies could not be listed: permission denied. Whether one selects these Pods is unverified.",
		}],
		steps: [
			step("Selector", "app=cert-manager"),
			step("Pods", "1 matched, 1 ready", [pod("cert-manager", "cert-manager-65b765f58f-2w8cs")]),
			step("Port http", "9402/TCP to targetPort 9402: 9402 on 1 Pod"),
			step("EndpointSlices", "Unverified: permission denied"),
			step("NetworkPolicies", "Unverified: permission denied"),
		],
		related: related([pod("cert-manager", "cert-manager-65b765f58f-2w8cs")], {
			change: { workload: object("Deployment", "apps/v1", "cert-manager", "cert-manager"), revision: "1", createdAt: "2026-06-29T09:45:00Z" },
			window: { start: "2026-06-29T09:40:00Z", end: PATH_READ_AT },
		}),
	})],
]);
