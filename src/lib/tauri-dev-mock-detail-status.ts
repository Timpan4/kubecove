import { budgetDocument, budgetSections } from "./tauri-dev-mock-budgets";
import { detailMetadataFor, detailStatusFor, detailSummaryFor } from "./tauri-dev-mock-details";
import type { HealthAssessment, JsonObject, ResourceDetailsFull, ResourceSummary } from "./types";

// Detail-tab fixture for the Details parity scenarios (`e2e/parity/scenarios/detail-status.json`).
// Only one Pod carries richer metadata, conditions and evidence, so other mock details keep their shape.
const TARGET_NAME = "payments-api-7d9c9b7f8d-x4m8v";

export const paymentsConfig = {
	data: { LOG_LEVEL: "info", "api-token": "fixture-hidden-config" },
	binaryData: { "logo.bin": "YWJj" },
};

export const paymentsPodSpec = {
	nodeName: "worker-payments-02",
	containers: [
		{
			name: "app",
			image: "example/payments-api",
			ports: [{ name: "http", containerPort: 8080, protocol: "TCP" }],
			env: [
				{ name: "MODE", value: "fixture-hidden-literal" },
				{ name: "AUTH", valueFrom: { secretKeyRef: { name: "payments-auth", key: "token" } } },
			],
			readinessProbe: { httpGet: { port: "http" } },
			resources: { requests: { cpu: "100m" }, limits: { memory: "256Mi" } },
		},
		{
			name: "sidecar",
			image: "example/sidecar",
			ports: [{ name: "metrics", containerPort: 9090, protocol: "TCP" }],
		},
	],
	volumes: [{ name: "settings", configMap: { name: "payments-api-config" } }],
};

function detailEvidence(summary: ResourceSummary): Pick<ResourceDetailsFull, "detailSections" | "containerPorts"> {
	if (summary.dynamic) return {};
	if (summary.kind === "Pod" && summary.namespace === "todo" && summary.name === "todo-web-54b7f7bdbc-5g7dz") {
		return { containerPorts: [
			{ container: "sidecar", port: 8181, name: "metrics", protocol: "TCP" },
			{ container: "web", port: 8181, name: "https-ui", protocol: "TCP" },
			{ container: "sidecar", port: 8125, name: "stats", protocol: "UDP" },
			{ container: "sidecar", port: 9001, protocol: "TCP" },
		] };
	}
	if (summary.namespace !== "payments") return {};
	const sections = budgetSections(summary);
	if (sections) return { detailSections: sections };
	if (summary.kind === "ConfigMap" && summary.name === "payments-api-config") {
		return {
			detailSections: [{
				title: "ConfigMap data",
				rows: [
					{ label: "LOG_LEVEL", value: paymentsConfig.data.LOG_LEVEL },
					{ label: "api-token", value: "REDACTED" },
					{ label: "logo.bin", value: "Binary" },
				],
			}],
		};
	}
	if (summary.kind !== "Pod" || !summary.name.startsWith("payments-api-")) return {};
	const { nodeName, containers, volumes } = paymentsPodSpec;
	return {
		containerPorts: containers.flatMap((container) => container.ports.map(({ name, containerPort, protocol }) => (
			{ container: container.name, name, port: containerPort, protocol }
		))),
		detailSections: [
			{ title: "Placement", rows: [
				{ label: "Node", value: nodeName },
				{ label: "Pod IP", value: summary.name === TARGET_NAME ? "10.42.2.19" : "10.42.2.20" },
			] },
			...containers.map((container) => ({
				title: `Container · ${container.name}`,
				rows: [
					{ label: "Image", value: container.image },
					...container.ports.map((p) => ({ label: "Port", value: `${p.name} · ${p.containerPort}/${p.protocol}` })),
					...(container.resources ? [
						{ label: "Requests", value: resourceQuantities(container.resources.requests) },
						{ label: "Limits", value: resourceQuantities(container.resources.limits) },
					] : []),
					...(container.readinessProbe ? [
						{ label: "Readiness", value: `HTTP · ${container.readinessProbe.httpGet.port}` },
					] : []),
					...(container.env ?? []).map(({ name, valueFrom }) => {
						const secret = valueFrom?.secretKeyRef;
						const source = secret ? `Secret ${secret.name}/${secret.key}` : "Literal";
						return { label: "Environment", value: `${name} · ${source}` };
					}),
				],
			})),
			{ title: "Volumes", rows: volumes.map(({ name, configMap }) => ({ label: name, value: `ConfigMap ${configMap.name}` })) },
		],
	};
}

function resourceQuantities(resources: Record<string, string>): string {
	return Object.entries(resources).map(([name, amount]) => `${name} ${amount}`).join(", ");
}

const health: HealthAssessment = {
	state: "needsAttention",
	completeness: "complete",
	winningSources: ["containerRestart"],
	reasons: ["Restart count was 3 before the last rollout"],
	evidence: [
		{ source: "kubernetes", raw: "Running", state: "healthy", current: true, reason: "Containers are running" },
		{ source: "containerRestart", raw: 3, state: "needsAttention", current: false, reason: "Restart count was 3 before the last rollout" },
	],
};

interface DetailStatusFixture {
	summary: ResourceSummary;
	metadata: JsonObject;
	status: JsonObject;
}

export function withDetailStatusFixture(details: ResourceDetailsFull): ResourceDetailsFull {
	const budget = budgetDocument(details.summary);
	if (budget) return { ...details, ...detailEvidence(details.summary), metadata: budget.metadata, status: budget.status };
	details = { ...details, ...detailEvidence(details.summary), summary: detailSummaryFor(details.summary), metadata: detailMetadataFor(details.summary), status: { ...details.status, ...detailStatusFor(details.summary) } };
	const fixture = detailStatusFixture(details.summary);
	if (!fixture) return details;
	return { ...details, summary: fixture.summary, metadata: fixture.metadata, status: { ...details.status, ...fixture.status } };
}

function detailStatusFixture(summary: ResourceSummary): DetailStatusFixture | undefined {
	if (summary.kind !== "Pod" || summary.namespace !== "payments" || summary.name !== TARGET_NAME) return undefined;
	return {
		summary: { ...summary, healthAssessment: health },
		metadata: {
			name: summary.name,
			namespace: summary.namespace,
			uid: "3f1d9c52-0b7e-4c1a-9d8e-7a2b6c4e1f10",
			resourceVersion: "714382",
			creationTimestamp: "2026-06-29T09:12:00Z",
			deletionTimestamp: "2026-06-29T09:45:00Z",
			finalizers: ["example.io/payment-drain"],
			labels: { "app.kubernetes.io/name": summary.name },
			annotations: { "kubecove.dev/mock": "true" },
		},
		status: {
			conditions: [
				{ type: "PodScheduled", status: "True", lastTransitionTime: "2026-06-29T09:12:00Z" },
				{
					type: "ContainersReady",
					status: "False",
					reason: "ContainersNotReady",
					message: "Sidecar is still warming its cache.",
					lastTransitionTime: "2026-06-29T09:40:00Z",
				},
			],
			hostIP: "10.0.4.27",
			qosClass: "Burstable",
		},
	};
}
