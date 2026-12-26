import type { DeliveryBasis, DeliveryObjectRef, DeliveryRevision } from "./delivery-types";
import type { SourceConsumer, SourceConsumers, SourceContextCoverage, SourceOrigin } from "./source-consumers-types";
import type { MockArgs } from "./tauri-dev-mock-contract";
import { mockHealthAssessment, now, res } from "./tauri-dev-mock-data";
import type { ResourceSummary } from "./types";

// Consumers of the mock sources (`e2e/parity/scenarios/source-consumers.json`). Summaries and gaps
// read as `commands/delivery/consumers.rs` writes them.

const OTHER = "admin@solid-k8s";
const DENIED = "docker-desktop";
const AVAILABLE = "82ca371d5e6f70819a2b3c4d5e6f708192a3b4c5";
const OLDER = "6f2d1c8a4b3e5d7f9081a2b3c4d5e6f708192a3b";
const REPOSITORY = "git.example.test/platform/fleet";
const URL = `https://${REPOSITORY}.git`;
const APIS = {
	Application: ["argoproj.io/v1alpha1", "applications"],
	ApplicationSet: ["argoproj.io/v1alpha1", "applicationsets"],
	GitRepository: ["source.toolkit.fluxcd.io/v1", "gitrepositories"],
	HelmChart: ["source.toolkit.fluxcd.io/v1", "helmcharts"],
	HelmRelease: ["helm.toolkit.fluxcd.io/v2", "helmreleases"],
	Kustomization: ["kustomize.toolkit.fluxcd.io/v1", "kustomizations"],
} as const;
type Kind = keyof typeof APIS;

const isKind = (kind: string): kind is Kind => Object.hasOwn(APIS, kind);

const ref = (cluster: string, kind: Kind, namespace: string, name: string, uid?: string): DeliveryObjectRef =>
	({ cluster, apiVersion: APIS[kind][0], kind, namespace, name, ...(uid && { uid }) });

const revision = (object: DeliveryObjectRef, role: DeliveryRevision["role"], value: string, field: string): DeliveryRevision =>
	({ role, value, evidence: { basis: role === "configured" ? "declared" : "controllerReport", object, field } });

type Link = [basis: DeliveryBasis, field: string];

function consumer(object: DeliveryObjectRef, via: DeliveryObjectRef, links: Link[], applied: [string, string], rest: Partial<SourceConsumer> = {}): SourceConsumer {
	return {
		provider: object.kind.startsWith("Application") ? "argo" : "flux",
		object,
		via,
		depth: 1,
		basis: links[0][0],
		links: links.map(([basis, field]) => ({ basis, object, field })),
		applied: revision(object, "applied", ...applied),
		revisionState: applied[0].includes(AVAILABLE) ? "has" : "lacks",
		...rest,
	};
}

const applied = (commit: string): [string, string] => [`main@sha1:${commit}`, "status.lastAppliedRevision"];
const inferred = { repository: REPOSITORY };

/** What uses `git.example.test/platform/fleet`, seen from one of the objects that name it. */
function fleet(source: DeliveryObjectRef, declared: boolean): SourceConsumer[] {
	const own = source.cluster;
	const basis: DeliveryBasis = declared ? "declared" : "inferred";
	const repository = ref(own, "GitRepository", "flux-system", "platform");
	const base = declared ? 1 : 2;
	const step = { basis, depth: base };
	const chart = ref(own, "HelmChart", "flux-system", "platform-gateway", "mock-uid-gateway-chart");
	const consumers: SourceConsumer[] = [
		consumer(chart, repository, [["declared", "spec.sourceRef"]], [`main@sha1:${AVAILABLE}`, "status.observedSourceArtifactRevision"], step),
		consumer(ref(own, "HelmRelease", "platform", "gateway", "mock-uid-gateway-release"), chart, [["controllerReport", "status.helmChart"], ["declared", "spec.chart.spec.sourceRef"]], ["1.4.2", "status.history[0].chartVersion"], {
			basis: declared ? "controllerReport" : "inferred", depth: base + 1, revisionState: "has",
		}),
		consumer(ref(own, "Kustomization", "flux-system", "infrastructure", "mock-uid-infrastructure"), repository, [["declared", "spec.sourceRef"]], applied(OLDER), step),
		consumer(ref(own, "Kustomization", "tenant-catalog", "catalog-config", "mock-uid-catalog-config"), repository, [["declared", "spec.sourceRef"]], applied(AVAILABLE), step),
	];
	if (!declared) {
		consumers.unshift(consumer(repository, source, [["inferred", "spec.url"]], [`main@sha1:${AVAILABLE}`, "status.artifact.revision"], inferred));
	} else {
		consumers.push(consumer(ref(own, "Application", "argocd", "platform-metrics", "mock-uid-platform-metrics"), source, [["inferred", "spec.source.repoURL"]], [AVAILABLE, "status.sync.revision"], {
			...inferred, generatedBy: ref(own, "ApplicationSet", "argocd", "platform", "mock-uid-platform-set"),
		}));
	}
	return consumers;
}

/** The same repository in the other context, under another name and spelling. */
function fleetElsewhere(source: DeliveryObjectRef): SourceConsumer[] {
	const mirror = ref(OTHER, "GitRepository", "flux-system", "fleet-mirror", "mock-uid-fleet-mirror");
	return [
		consumer(ref(OTHER, "Application", "argocd", "edge-previews", "mock-uid-edge-previews"), source, [["inferred", "spec.sources[1].repoURL"]], [OLDER, "status.sync.revisions[1]"], {
			...inferred, differs: "Follows release-1.4, not main.",
		}),
		consumer(mirror, source, [["inferred", "spec.url"]], [`main@sha1:${AVAILABLE}`, "status.artifact.revision"], inferred),
		consumer(ref(OTHER, "Kustomization", "flux-system", "edge", "mock-uid-edge"), mirror, [["declared", "spec.sourceRef"]], applied(OLDER), { basis: "inferred", depth: 2 }),
	];
}

interface Script {
	consumers: SourceConsumer[];
	elsewhere?: SourceConsumer[];
	origin: Omit<SourceOrigin, "label"> & { label?: string };
	/** A HelmChart is named only inside its own cluster. */
	ownClusterOnly?: boolean;
}

function scripts(cluster: string): Map<string, Script> {
	const platform = ref(cluster, "GitRepository", "flux-system", "platform");
	const chart = ref(cluster, "HelmChart", "flux-system", "platform-gateway", "mock-uid-gateway-chart");
	const release = ref(cluster, "HelmRelease", "platform", "gateway", "mock-uid-gateway-release");
	const ingress = ref(cluster, "Application", "argocd", "platform-ingress");
	const catalog = ref(cluster, "Application", "argocd", "tenant-catalog");
	const declares = (app: DeliveryObjectRef, label: string, path?: string): Script["origin"] => ({
		label, path,
		configured: revision(app, "configured", "main", "spec.source.targetRevision"),
		available: revision(app, "available", AVAILABLE, "status.sync.revision"),
	});
	return new Map([
		["GitRepository/flux-system/platform", {
			origin: {
				configured: revision(platform, "configured", "main", "spec.ref.branch"),
				available: revision(platform, "available", `main@sha1:${AVAILABLE}`, "status.artifact.revision"),
			},
			consumers: fleet(platform, true),
			elsewhere: fleetElsewhere(platform),
		}],
		["HelmChart/flux-system/platform-gateway", {
			origin: { available: revision(chart, "available", "1.4.2", "status.artifact.revision") },
			ownClusterOnly: true,
			consumers: [consumer(release, chart, [["controllerReport", "status.helmChart"], ["declared", "spec.chart.spec.sourceRef"]], ["1.4.2", "status.history[0].chartVersion"], { revisionState: "has" })],
		}],
		["Application/argocd/platform-ingress", {
			origin: declares(ingress, URL, "overlays/staging"),
			consumers: fleet(ingress, false),
			elsewhere: fleetElsewhere(ingress),
		}],
		["Application/argocd/tenant-catalog", {
			origin: declares(catalog, "https://git.example.test/tenants/catalog.git"),
			consumers: [],
		}],
	]);
}

/** The mirror as its own context sees it: `edge` names it, and the previews only share its address. */
function mirrorScripts(): Map<string, Script> {
	const mirror = ref(OTHER, "GitRepository", "flux-system", "fleet-mirror", "mock-uid-fleet-mirror");
	const [previews, , edge] = fleetElsewhere(mirror);
	return new Map([["GitRepository/flux-system/fleet-mirror", {
		origin: {
			configured: revision(mirror, "configured", "main", "spec.ref.branch"),
			available: revision(mirror, "available", `main@sha1:${AVAILABLE}`, "status.artifact.revision"),
		},
		consumers: [{ ...edge, basis: "declared", depth: 1 }, previews],
	}]]);
}

const scriptsIn = (cluster: string) => cluster === "mock-dev" ? scripts(cluster) : cluster === OTHER ? mirrorScripts() : undefined;

/** `Kind/namespace/name` of every source in `cluster` with its own answer, for the GPUI fixture export. */
export const scriptedSourceTargets = (cluster: string): string[] => [...scriptsIn(cluster)?.keys() ?? []];

const plural = (count: number, noun: string) => `${count} ${noun}${count === 1 ? "" : "s"}`;

export function sourceConsumersMock({ clusterContext = "mock-dev", target, scope }: MockArgs): SourceConsumers {
	if (!target?.namespace || !isKind(target.kind)) throw { kind: "unsupportedOperation", message: "unsupported source kind" };
	const { kind, namespace, name, uid } = target;
	const script = scriptsIn(clusterContext)?.get(`${kind}/${namespace}/${name}`);
	const contexts = (scope?.contexts ?? []).filter((context) => context !== clusterContext);
	const coverage: SourceContextCoverage[] = [
		{ cluster: clusterContext, state: "complete", gaps: [] },
		...contexts.map((cluster): SourceContextCoverage => {
			if (script?.ownClusterOnly) return { cluster, state: "notSearched", gaps: [] };
			if (cluster !== DENIED) return { cluster, state: "complete", gaps: [] };
			return { cluster, state: "incomplete", gaps: [{ reason: "denied", message: `Nothing was read in ${cluster}: access was denied.` }] };
		}),
	];
	const consumers = [
		...(script?.consumers ?? []),
		...(contexts.includes(OTHER) ? script?.elsewhere ?? [] : []),
	];
	const complete = coverage.every(({ state }) => state !== "incomplete");
	const read = coverage.filter(({ state }) => state !== "notSearched").length;
	const found = `${plural(consumers.length, "consumer")} in ${plural(new Set(consumers.map(({ object }) => object.cluster)).size, "context")}.`;
	const none = complete ? `No consumers in the ${plural(read, "context")} read.` : "Coverage is incomplete, so consumers cannot be ruled out.";
	return {
		readAt: now,
		source: ref(clusterContext, kind, namespace, name, uid),
		identity: uid ? "verified" : "nameOnly",
		origins: script ? [{ label: kind === "HelmChart" ? "./charts/gateway" : URL, ...script.origin }] : [],
		consumers,
		total: consumers.length,
		depthLimit: 5,
		coverage,
		complete,
		summary: consumers.length === 0 ? none : complete ? found : `${found} Coverage is incomplete, so there may be more.`,
		gaps: [],
	};
}

const consumerObject = (cluster: string, kind: Kind, namespace: string, name: string, uid: string, status = "True"): ResourceSummary => {
	const [apiVersion, pluralName] = APIS[kind];
	const [group, version] = apiVersion.split("/");
	return res(kind, name, namespace, "unknown", undefined, status, undefined, "none", {
		cluster, apiVersion, group, version, plural: pluralName, namespaced: true, dynamic: true, uid,
		healthAssessment: mockHealthAssessment("notEvaluated", status),
	});
};

/** Consumers and manifest owners that no mock list shows. Their details exist, so no table gains a row. */
export const consumerObjects: ResourceSummary[] = [
	consumerObject("mock-dev", "HelmChart", "flux-system", "platform-gateway", "mock-uid-gateway-chart"),
	consumerObject("mock-dev", "HelmRelease", "platform", "gateway", "mock-uid-gateway-release"),
	consumerObject("mock-dev", "HelmRelease", "flux-system", "checkout", "mock-uid-checkout-release"),
	consumerObject("mock-dev", "Kustomization", "tenant-catalog", "catalog-config", "mock-uid-catalog-config"),
	consumerObject(OTHER, "Application", "argocd", "edge-previews", "mock-uid-edge-previews", "OutOfSync"),
	consumerObject(OTHER, "GitRepository", "flux-system", "fleet-mirror", "mock-uid-fleet-mirror"),
	consumerObject(OTHER, "Kustomization", "flux-system", "edge", "mock-uid-edge"),
];

export const sourceConsumerObject = (cluster: string | undefined, kind: string | undefined, namespace: string | null | undefined, name: string | undefined): ResourceSummary | undefined =>
	consumerObjects.find((row) => row.cluster === (cluster ?? "mock-dev") && row.kind === kind && row.namespace === namespace && row.name === name);
