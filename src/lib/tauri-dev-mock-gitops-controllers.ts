import type { GitOpsController, GitOpsControllerHealth, GitOpsControllerInstance, GitOpsProviderHealth } from "./gitops-controllers";
import { controllerResource } from "@/features/gitops/controller-health";
import type { ResourceSummary } from "./types";
import { now } from "./tauri-dev-mock-data";

/**
 * `denied` is a user who may read `argocd` but not `flux-system` or the cluster.
 * `noFluxImages` is a cluster without the optional Flux image controllers and their CRDs.
 */
export const GITOPS_CONTROLLER_MODES = ["healthy", "degraded", "core", "denied", "noFluxImages"] as const;
export type GitOpsControllerMode = (typeof GITOPS_CONTROLLER_MODES)[number];
let mode: GitOpsControllerMode = "healthy";
export function configureGitOpsControllers(next: GitOpsControllerMode) { mode = next; }

function controller(component: string, namespace: string, version: string, extra: Partial<GitOpsController> = {}): GitOpsController {
	const name = namespace === "argocd" ? `argocd-${component}` : component;
	return {
		component, kind: "Deployment", name, namespace, uid: `mock-${name}`,
		readyReplicas: 1, desiredReplicas: 1, state: "ready",
		version, versionSource: "imageTag", restarts: 0, podsPartial: false, failing: [],
		lastTransition: now, lastTransitionSource: "deploymentAvailable",
		...extra,
	};
}

const ARGO_VERSION = "v3.4.1";
const applicationController = controller("application-controller", "argocd", ARGO_VERSION, { kind: "StatefulSet", restarts: 1, lastTransitionSource: "podReady" });
const redis = controller("redis", "argocd", "", { version: null, versionSource: "digestOnly" });

function argoInstance(): GitOpsControllerInstance {
	const base = { namespace: "argocd", instance: null, core: false, complete: true };
	if (mode === "core") return {
		...base,
		core: true,
		controllers: [applicationController, controller("repo-server", "argocd", ARGO_VERSION), controller("applicationset-controller", "argocd", ARGO_VERSION), redis],
		absent: ["server", "notifications-controller", "dex-server"].map((component) => ({ component, expected: false })),
	};
	const repoServer = mode === "degraded"
		? controller("repo-server", "argocd", ARGO_VERSION, { readyReplicas: 0, state: "degraded", restarts: 14, failing: [{ pod: "argocd-repo-server-6b9d7c-x2x7k", container: "argocd-repo-server", reason: "CrashLoopBackOff" }] })
		: controller("repo-server", "argocd", ARGO_VERSION);
	return {
		...base,
		controllers: [
			applicationController,
			repoServer,
			controller("server", "argocd", ARGO_VERSION),
			controller("applicationset-controller", "argocd", ARGO_VERSION),
			redis,
			controller("notifications-controller", "argocd", ARGO_VERSION),
			controller("dex-server", "argocd", "v2.45.0"),
		],
		absent: [],
	};
}

function argo(): GitOpsProviderHealth {
	const denied = mode === "denied";
	return {
		provider: "argo",
		state: mode === "degraded" ? "degraded" : "ready",
		detail: mode === "degraded" ? "repo-server in argocd is degraded."
			: denied ? "Every controller found is ready. Other namespaces could not be read."
			: "Every controller found is ready.",
		instances: [argoInstance()],
		servedApis: ["Application", "ApplicationSet", "AppProject"].map((kind) => ({ group: "argoproj.io", kind, versions: ["v1alpha1"] })),
		missingKinds: [],
		unknownKinds: [],
		readGaps: denied ? ["list deployments.apps", "list statefulsets.apps"].map((permission) => ({ permission, namespace: null, outcome: "denied" })) : [],
	};
}

/** Whether discovery serves a Flux API group in the current mode. */
export function servesFluxGroup(group: string): boolean {
	return mode !== "noFluxImages" || group !== "image.toolkit.fluxcd.io";
}

const FLUX_IMAGE_KINDS = ["ImageRepository", "ImagePolicy", "ImageUpdateAutomation"];
const FLUX_IMAGE_CONTROLLERS = ["image-reflector-controller", "image-automation-controller"];

function flux(): GitOpsProviderHealth {
	const denied = mode === "denied";
	const images = mode !== "noFluxImages";
	const fluxApi = (area: string, kinds: string[], versions = ["v1"]) => kinds.map((kind) => ({ group: `${area}.toolkit.fluxcd.io`, kind, versions }));
	return {
		provider: "flux",
		state: denied ? "unreadable" : "ready",
		detail: denied
			? "No Flux controller was found where reads are allowed. It may be unreadable or run in another cluster."
			: "Every controller found is ready.",
		instances: denied ? [] : [{
			namespace: "flux-system",
			instance: "flux-system",
			core: false,
			complete: true,
			controllers: [
				controller("source-controller", "flux-system", "v1.8.0"),
				controller("kustomize-controller", "flux-system", "v1.8.0"),
				controller("helm-controller", "flux-system", "v1.5.0"),
				controller("notification-controller", "flux-system", "v2.8.0", { versionSource: "versionLabel" }),
				...(images ? FLUX_IMAGE_CONTROLLERS.map((component) => controller(component, "flux-system", "v1.1.0")) : []),
			],
			absent: images ? [] : FLUX_IMAGE_CONTROLLERS.map((component) => ({ component, expected: false })),
		}],
		servedApis: [
			...fluxApi("source", ["GitRepository", "OCIRepository", "HelmRepository", "HelmChart", "Bucket"]),
			...fluxApi("kustomize", ["Kustomization"]),
			...fluxApi("helm", ["HelmRelease"], ["v2"]),
			...fluxApi("notification", ["Provider", "Alert"], ["v1beta3"]),
			...fluxApi("notification", ["Receiver"]),
			...(images ? fluxApi("image", FLUX_IMAGE_KINDS) : []),
		],
		missingKinds: images ? [] : FLUX_IMAGE_KINDS,
		unknownKinds: [],
		readGaps: denied ? [
			{ permission: "list deployments.apps", namespace: null, outcome: "denied" },
			{ permission: "list deployments.apps", namespace: "flux-system", outcome: "denied" },
			{ permission: "list, watch, get helmreleases.helm.toolkit.fluxcd.io", namespace: null, outcome: "denied" },
		] : [],
	};
}

export function gitOpsControllerHealthMock(cluster = "mock-dev"): GitOpsControllerHealth {
	return { cluster, providers: [argo(), flux()] };
}

/** The summary the details read returns for a controller of the current mode. */
export function gitOpsControllerRow(cluster: string | undefined, kind: string | undefined, namespace: string | null | undefined, name: string | undefined): ResourceSummary | undefined {
	const health = gitOpsControllerHealthMock(cluster);
	const found = health.providers.flatMap((provider) => provider.instances).flatMap((instance) => instance.controllers)
		.find((item) => item.kind === kind && item.namespace === namespace && item.name === name);
	return found && controllerResource(found, health.cluster);
}
