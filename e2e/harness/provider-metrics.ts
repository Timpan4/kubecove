import { gzipSync } from "node:zlib";

/**
 * The samples that the lab's Prometheus starts with. Every value is a function of the offset from `base`, so a spec
 * can compute what it must read back. Nothing scrapes, so no other sample exists.
 */
export const metricFixture = {
	/** Of kube-prometheus' usual scrape interval, and of every query a spec sends. */
	intervalSeconds: 60,
	hours: 4,
	workload: "history",
	container: "app",
	/** Two namespaces hold the same names. */
	namespaces: { first: "e2e-history-a", second: "e2e-history-b" },
	clusterLabel: "cluster",
	clusters: { own: "lab", other: "elsewhere" },
	/** No series of the first namespace has a sample in here. */
	gap: { start: 90 * 60, end: 150 * 60 },
	/** The first container restarts at these offsets, the first time because it ran out of memory. */
	restarts: [190 * 60, 200 * 60, 210 * 60],
} as const;

const { first, second } = metricFixture.namespaces;
const { own, other } = metricFixture.clusters;
const MiB = 1024 * 1024;

export type RecordedPod = { cluster: string; namespace: string; pod: string; cores: number; throttled: number; memoryMiB: number; restarts: readonly number[] };
export const recordedPods: RecordedPod[] = [
	{ cluster: own, namespace: first, pod: "history-0", cores: 0.25, throttled: 0.2, memoryMiB: 64, restarts: metricFixture.restarts },
	{ cluster: own, namespace: first, pod: "history-1", cores: 0.5, throttled: 0, memoryMiB: 96, restarts: [] },
	{ cluster: own, namespace: second, pod: "history-0", cores: 0.75, throttled: 0.4, memoryMiB: 128, restarts: [] },
	{ cluster: other, namespace: first, pod: "history-0", cores: 2, throttled: 0.8, memoryMiB: 512, restarts: [] },
];

const inGap = ({ namespace, cluster }: RecordedPod, offset: number) => cluster === own && namespace === first && offset >= metricFixture.gap.start && offset < metricFixture.gap.end;
export const memoryAt = ({ memoryMiB }: RecordedPod, offset: number) => (memoryMiB + Math.floor(offset / 600)) * MiB;
export const restartsAt = ({ restarts }: RecordedPod, offset: number) => restarts.filter((at) => at <= offset).length;

/** Ends a little before `now` and starts on a multiple of the interval, so query steps hit samples exactly. */
export function recordingBase(now: number) {
	return Math.floor(now / 300) * 300 - metricFixture.hours * 3600;
}

type Labels = Record<string, string>;
const line = (name: string, labels: Labels, value: number, time: number) =>
	`${name}{${Object.entries(labels).map(([key, text]) => `${key}="${text}"`).join(",")}} ${value} ${time}`;

/** Label sets as the kubelet's cAdvisor endpoint and kube-state-metrics export them. */
function series(pod: RecordedPod): { name: string; labels: Labels; value: (offset: number) => number }[] {
	const shared = { cluster: pod.cluster, namespace: pod.namespace, pod: pod.pod };
	const id = `/kubepods.slice/${pod.cluster}-${pod.namespace}-${pod.pod}`;
	const cadvisor = { ...shared, job: "kubelet", metrics_path: "/metrics/cadvisor", node: "lab-control-plane", instance: "10.0.0.1:10250" };
	const container = { ...cadvisor, container: metricFixture.container, id: `${id}/app`, image: "docker.io/library/busybox:1.38.0", name: `app-${pod.pod}` };
	// The kubelet also reports the Pod's own cgroup, without a container. Adding it up would double every value.
	const sandbox = { ...cadvisor, id };
	const state = { ...shared, job: "kube-state-metrics", instance: "10.0.0.2:8080" };
	const stateContainer = { ...state, container: metricFixture.container, uid: `uid-${pod.pod}` };
	// Away from zero, where Prometheus limits how far it extrapolates a counter.
	const counter = (perSecond: number) => (offset: number) => 100_000 + perSecond * offset;
	const cpu = counter(pod.cores);
	const memory = (offset: number) => memoryAt(pod, offset);
	const restarts = (offset: number) => restartsAt(pod, offset);
	return [
		...[container, sandbox].flatMap((labels) => [
			{ name: "container_cpu_usage_seconds_total", labels: { ...labels, cpu: "total" }, value: cpu },
			{ name: "container_memory_working_set_bytes", labels, value: memory },
			{ name: "container_cpu_cfs_periods_total", labels, value: counter(10) },
			{ name: "container_cpu_cfs_throttled_periods_total", labels, value: counter(10 * pod.throttled) },
		]),
		{ name: "container_oom_events_total", labels: container, value: (offset) => Math.min(1, restarts(offset)) },
		{ name: "kube_pod_container_status_restarts_total", labels: stateContainer, value: restarts },
		{ name: "kube_pod_container_status_last_terminated_reason", labels: { ...stateContainer, reason: "OOMKilled" }, value: (offset) => Math.min(1, restarts(offset)) },
		{ name: "kube_pod_container_resource_limits", labels: { ...stateContainer, node: "lab-control-plane", resource: "memory", unit: "byte" }, value: () => 1024 * MiB },
		{ name: "kube_pod_info", labels: { ...state, uid: `uid-${pod.pod}`, node: "lab-control-plane", created_by_kind: "StatefulSet", created_by_name: metricFixture.workload }, value: () => 1 },
		{ name: "kube_pod_owner", labels: { ...state, uid: `uid-${pod.pod}`, owner_kind: "StatefulSet", owner_name: metricFixture.workload, owner_is_controller: "true" }, value: () => 1 },
	];
}

/** OpenMetrics text for `promtool tsdb create-blocks-from openmetrics`. */
export function recordedSamples(base: number) {
	const all = recordedPods.flatMap((pod) => series(pod).map((entry) => ({ ...entry, pod })));
	const names = [...new Set(all.map(({ name }) => name))];
	const lines: string[] = [];
	// A metric family must not be interrupted by another one.
	for (const name of names) for (const { labels, value, pod } of all.filter((entry) => entry.name === name)) {
		for (let offset = 0; offset <= metricFixture.hours * 3600; offset += metricFixture.intervalSeconds) {
			if (!inGap(pod, offset)) lines.push(line(name, labels, value(offset), base + offset));
		}
	}
	return `${lines.join("\n")}\n# EOF\n`;
}

export const packedSamples = (base: number) => gzipSync(recordedSamples(base), { level: 9 }).toString("base64");
