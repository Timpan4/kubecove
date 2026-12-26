import { readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import type { JsonObject } from "../../src/lib/types";
import { type LabObject, markOwned } from "./lab-owner";
import type { Ownership } from "./ownership";
import { costRecording } from "./provider-cost";
import { packedSamples, recordingBase } from "./provider-metrics";
import type { ProviderFixture } from "./provider-options";
import { providerImages, validateProviderPins } from "./provider-pins";
import { namespaceObject } from "./recovery-fixtures";

export const providerNamespace = "e2e-providers";
/** Records when the samples start and which interval the costs miss, for the specs. */
export const recordingName = "recorded-providers";
export const providerServices = {
	prometheus: { service: "prometheus", port: 9090 },
	silent: { service: "silent", port: 9090 },
	cost: { service: "opencost", port: 9003 },
	costLive: { service: "opencost-live", port: 9003 },
	charts: { service: "charts", port: 8080 },
} as const;
export const inCluster = ({ service, port }: { service: string; port: number }) => `${service}.${providerNamespace}.svc.cluster.local:${port}`;

export const openCostChart = {
	version: "2.5.37",
	url: "https://github.com/opencost/opencost-helm-chart/releases/download/opencost-2.5.37/opencost-2.5.37.tgz",
	sha256: "b11f5e0cb3c394fd1e2b9a56f4ffa72ab1dedde2cdf8672b12c6ef8430a1f35d",
} as const;
const openCostValues = "e2e/fixtures/providers/opencost-values.yaml";
const serverSource = "e2e/fixtures/providers/server.ts";

const user = 65534;
const metadata = (name: string) => ({ name, namespace: providerNamespace, labels: { "app.kubernetes.io/name": name } });
const configMap = (name: string, content: { data?: Record<string, string>; binaryData?: Record<string, string> }): LabObject => ({ apiVersion: "v1", kind: "ConfigMap", metadata: metadata(name), ...content });
const service = (name: string, selector: string, port: number): LabObject => ({
	apiVersion: "v1", kind: "Service", metadata: metadata(name),
	spec: { selector: { "app.kubernetes.io/name": selector }, ports: [{ port, targetPort: port }] },
});
type PodParts = { containers: JsonObject[]; initContainers?: JsonObject[]; volumes: JsonObject[]; serviceAccountName?: string };
function deployment(name: string, { containers, initContainers = [], ...pod }: PodParts): LabObject {
	const secured = (container: JsonObject) => ({ ...container, securityContext: { allowPrivilegeEscalation: false, readOnlyRootFilesystem: true, capabilities: { drop: ["ALL"] } } });
	const labels = { "app.kubernetes.io/name": name };
	return {
		apiVersion: "apps/v1", kind: "Deployment", metadata: metadata(name),
		spec: {
			replicas: 1, strategy: { type: "Recreate" }, selector: { matchLabels: labels },
			template: {
				metadata: { labels },
				spec: {
					automountServiceAccountToken: Boolean(pod.serviceAccountName), terminationGracePeriodSeconds: 5,
					securityContext: { runAsNonRoot: true, runAsUser: user, runAsGroup: user, fsGroup: user, seccompProfile: { type: "RuntimeDefault" } },
					containers: containers.map(secured), initContainers: initContainers.map(secured), ...pod,
				},
			},
		},
	};
}
const limits = (memory: number, limit: number) => ({ requests: { cpu: "10m", memory: `${memory}Mi` }, limits: { cpu: "500m", memory: `${limit}Mi` } });

const prometheusArgs = ["--config.file=/config/prometheus.yml", "--storage.tsdb.path=/data/tsdb", "--storage.tsdb.retention.time=30d"];
const prometheusContainer = {
	name: "prometheus", image: providerImages.prometheus, args: prometheusArgs, ports: [{ containerPort: 9090 }],
	readinessProbe: { httpGet: { path: "/-/ready", port: 9090 }, periodSeconds: 2 }, resources: limits(64, 256),
	volumeMounts: [{ name: "config", mountPath: "/config", readOnly: true }, { name: "data", mountPath: "/data" }],
};

/** A Prometheus that scrapes nothing and starts with the recorded blocks. */
export function recordedPrometheus(base: number): LabObject[] {
	const { service: name, port } = providerServices.prometheus;
	const mounts = [{ name: "config", mountPath: "/config", readOnly: true }, { name: "data", mountPath: "/data" }];
	// promtool collects its samples in the temporary directory, and the root filesystem is read-only.
	const env = [{ name: "TMPDIR", value: "/data" }];
	return [
		configMap(name, { data: { "prometheus.yml": "global: {}\n" }, binaryData: { "samples.gz": packedSamples(base) } }),
		deployment(name, {
			initContainers: [
				{ name: "unpack", image: providerImages.busybox, command: ["sh", "-c", "gunzip -c /config/samples.gz > /data/samples.om"], volumeMounts: mounts, resources: limits(8, 64) },
				{ name: "blocks", image: providerImages.prometheus, command: ["/bin/promtool"], args: ["tsdb", "create-blocks-from", "openmetrics", "/data/samples.om", "/data/tsdb"], env, volumeMounts: mounts, resources: limits(64, 256) },
			],
			containers: [prometheusContainer],
			volumes: [{ name: "config", configMap: { name } }, { name: "data", emptyDir: {} }],
		}),
		service(name, name, port),
	];
}

/** The Prometheus of the real OpenCost. It reads the kubelet through the API server and OpenCost's own metrics. */
export function livePrometheus(): LabObject[] {
	const name = "prometheus-live";
	const token = "/var/run/secrets/kubernetes.io/serviceaccount/token";
	const api = { scheme: "https", tls_config: { ca_file: "/var/run/secrets/kubernetes.io/serviceaccount/ca.crt" }, authorization: { credentials_file: token } };
	const nodes = (job: string, path: string) => ({
		job_name: job, ...api, kubernetes_sd_configs: [{ role: "node" }],
		relabel_configs: [
			{ target_label: "__address__", replacement: "kubernetes.default.svc:443" },
			{ source_labels: ["__meta_kubernetes_node_name"], target_label: "__metrics_path__", replacement: `/api/v1/nodes/$1/proxy/${path}` },
			{ source_labels: ["__meta_kubernetes_node_name"], target_label: "node" },
		],
	});
	const config = {
		global: { scrape_interval: "15s" },
		scrape_configs: [nodes("kubelet", "metrics"), nodes("cadvisor", "metrics/cadvisor"), { job_name: "opencost", honor_labels: true, static_configs: [{ targets: [inCluster(providerServices.costLive)] }] }],
	};
	const role = "e2e-prometheus-live";
	return [
		{ apiVersion: "v1", kind: "ServiceAccount", metadata: metadata(name) },
		{ apiVersion: "rbac.authorization.k8s.io/v1", kind: "ClusterRole", metadata: { name: role }, rules: [{ apiGroups: [""], resources: ["nodes"], verbs: ["get", "list", "watch"] }, { apiGroups: [""], resources: ["nodes/proxy", "nodes/metrics"], verbs: ["get"] }] },
		{ apiVersion: "rbac.authorization.k8s.io/v1", kind: "ClusterRoleBinding", metadata: { name: role }, roleRef: { apiGroup: "rbac.authorization.k8s.io", kind: "ClusterRole", name: role }, subjects: [{ kind: "ServiceAccount", name, namespace: providerNamespace }] },
		// Prometheus reads JSON, because it is YAML.
		configMap(name, { data: { "prometheus.yml": JSON.stringify(config) } }),
		deployment(name, { serviceAccountName: name, containers: [{ ...prometheusContainer, resources: limits(96, 384) }], volumes: [{ name: "config", configMap: { name } }, { name: "data", emptyDir: {} }] }),
		service(name, name, 9090),
	];
}

/** One small server with the recorded OpenCost, an address that never answers, and the chart repository. */
export function fixtureServer(source: string, now: number): LabObject[] {
	const name = "fixture-server";
	return [
		configMap(name, { data: { "server.ts": source, "cost.json": JSON.stringify(costRecording(now)) } }),
		deployment(name, {
			containers: [{
				name: "server", image: providerImages.bun, command: ["bun"], args: ["/config/server.ts", "/config/cost.json"],
				env: [{ name: "HOME", value: "/tmp" }], ports: [8080, 9003, 9090].map((containerPort) => ({ containerPort })),
				readinessProbe: { httpGet: { path: "/healthz", port: 8080 }, periodSeconds: 2 }, resources: limits(48, 192),
				volumeMounts: [{ name: "config", mountPath: "/config", readOnly: true }, { name: "tmp", mountPath: "/tmp" }],
			}],
			volumes: [{ name: "config", configMap: { name } }, { name: "tmp", emptyDir: {} }],
		}),
		...[providerServices.cost, providerServices.silent, providerServices.charts].map(({ service: alias, port }) => service(alias, name, port)),
	];
}

type Tools = {
	record: Ownership;
	fixtures: readonly ProviderFixture[];
	verified: (name: string, url: string, sha256: string) => Promise<string>;
	helm: (args: string[]) => Promise<{ stdout: string }>;
	kubectl: (args: string[]) => Promise<{ stdout: string }>;
	apply: (file: string) => Promise<void>;
};

/** What `--fixtures` adds to the runner's own cluster. Deleting that cluster removes all of it. */
export async function installProviders({ record, fixtures, verified, helm, kubectl, apply }: Tools) {
	validateProviderPins();
	const wants = (...names: ProviderFixture[]) => names.some((name) => fixtures.includes(name));
	if (!wants("metrics", "cost", "cost-live", "helm")) return;
	const now = Math.floor(Date.now() / 1000);
	const base = recordingBase(now);
	const { gapStart, gapEnd } = costRecording(now);
	const objects = [
		namespaceObject(providerNamespace),
		configMap(recordingName, { data: { base: String(base), gapStart: String(gapStart), gapEnd: String(gapEnd) } }),
		...wants("metrics") ? recordedPrometheus(base) : [],
		...wants("cost-live") ? livePrometheus() : [],
		...wants("metrics", "cost", "helm") ? fixtureServer(await readFile(serverSource, "utf8"), now) : [],
	];
	const file = join(record.dir, "providers.json");
	await writeFile(file, JSON.stringify({ apiVersion: "v1", kind: "List", items: objects.map((object) => markOwned(object, record.cluster)) }));
	await apply(file);
	if (wants("cost-live")) {
		const chart = await verified(`opencost-${openCostChart.version}.tgz`, openCostChart.url, openCostChart.sha256);
		const rendered = join(record.dir, "opencost.yaml");
		await writeFile(rendered, (await helm(["template", providerServices.costLive.service, chart, "--namespace", providerNamespace, "--values", openCostValues])).stdout);
		await apply(rendered);
	}
	await kubectl(["wait", "--for=condition=Available", "deployment", "--all", "-n", providerNamespace, "--timeout=300s"]);
}

/** Builds the Helm renderer into `rust/bin`, where the lab's debug server finds it. It needs Go. */
export async function buildHelmEngine(fixtures: readonly ProviderFixture[], execute: (command: string, args: string[]) => Promise<{ stdout: string }>) {
	if (fixtures.includes("helm")) await execute("node", ["scripts/helm-engine.mjs"]);
}

export const providerAssets = { images: providerImages, openCostChart };
