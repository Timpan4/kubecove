import { stringify } from "yaml";
import { fluxNamespace } from "./flux";
import type { GitEdit } from "./git-edit";
import { gitHttpUrl } from "./git-http";
import { gitRepositoryUrl } from "./lab";
import { type LabObject, markOwned } from "./lab-owner";

const image = "busybox:1.38.0@sha256:fd7dc98638c8e305f4dc34e979f1c0fdfdcaeb0fbf8fcff77ae834b6da3d7e6e";
const restricted = { allowPrivilegeEscalation: false, capabilities: { drop: ["ALL"] } };
const podSecurity = { runAsNonRoot: true, runAsUser: 65534, runAsGroup: 65534, seccompProfile: { type: "RuntimeDefault" } };

/**
 * What one commit delivers.
 * - `ready`: new Pods that become ready only after `readyAfterSeconds`.
 * - `crash`: Kubernetes accepts the change and its new Pods exit.
 * - `rejected`: Kubernetes refuses the change, because a Deployment's selector cannot change.
 * - `hold`: a PreSync hook keeps the Argo CD sync running until it ends or is terminated.
 */
export type DeliveryMode = "ready" | "crash" | "rejected" | "hold";
export type Delivery = { name: string; namespace: string; owner: string; mode: DeliveryMode; marker: string };

export const readyAfterSeconds = 10;
const holdSeconds = 180;

const toYaml = (objects: LabObject[], owner: string) => objects.map((object) => stringify(markOwned(object, owner))).join("---\n");

export function deploymentObject({ name, namespace, mode, marker }: Omit<Delivery, "owner">): LabObject {
	const labels = { "app.kubernetes.io/name": mode === "rejected" ? `${name}-renamed` : name };
	const run = mode === "crash" ? "exit 1" : "mkdir -p /tmp/www; echo ok >/tmp/www/index.html; exec httpd -f -p 8080 -h /tmp/www";
	return {
		apiVersion: "apps/v1", kind: "Deployment", metadata: { name, namespace },
		spec: {
			replicas: 1, progressDeadlineSeconds: 45,
			// The old Pod stays ready beside a failing one, so its health can never pass for a recovery.
			strategy: { type: "RollingUpdate", rollingUpdate: { maxUnavailable: 0, maxSurge: 1 } },
			selector: { matchLabels: labels },
			template: {
				metadata: { labels },
				spec: {
					automountServiceAccountToken: false, terminationGracePeriodSeconds: 1, securityContext: podSecurity,
					containers: [{
						name: "app", image, command: ["sh", "-c", `echo ${marker}; ${run}`],
						ports: [{ name: "http", containerPort: 8080 }],
						readinessProbe: { httpGet: { path: "/", port: "http" }, initialDelaySeconds: readyAfterSeconds, periodSeconds: 1 },
						resources: { requests: { cpu: "10m", memory: "16Mi" }, limits: { cpu: "100m", memory: "64Mi" } },
						securityContext: restricted,
					}],
				},
			},
		},
	};
}

/** Pods with predictable names that do nothing. */
export function sleepingSet({ name, namespace, container, replicas }: { name: string; namespace: string; container: string; replicas: number }): LabObject {
	const labels = { "app.kubernetes.io/name": name };
	return {
		apiVersion: "apps/v1", kind: "StatefulSet", metadata: { name, namespace },
		spec: {
			replicas, serviceName: name, podManagementPolicy: "Parallel", selector: { matchLabels: labels },
			template: {
				metadata: { labels },
				spec: {
					automountServiceAccountToken: false, terminationGracePeriodSeconds: 1, securityContext: podSecurity,
					containers: [{ name: container, image, command: ["sleep", "infinity"], securityContext: restricted, resources: { requests: { cpu: "5m", memory: "8Mi" }, limits: { cpu: "50m", memory: "16Mi" } } }],
				},
			},
		},
	};
}

/** A small Pod spec that runs one command and ends. */
const taskPod = (command: string[]) => ({
	restartPolicy: "Never", automountServiceAccountToken: false, terminationGracePeriodSeconds: 1, securityContext: podSecurity,
	containers: [{ name: "task", image, command, securityContext: restricted, resources: { requests: { cpu: "5m", memory: "8Mi" }, limits: { cpu: "50m", memory: "32Mi" } } }],
});
const jobSpec = (command: string[]) => ({ backoffLimit: 0, template: { spec: taskPod(command) } });

const holdHook = ({ name, namespace }: Delivery): LabObject => ({
	apiVersion: "batch/v1", kind: "Job",
	metadata: { name: `${name}-hold`, namespace, annotations: { "argocd.argoproj.io/hook": "PreSync", "argocd.argoproj.io/hook-delete-policy": "BeforeHookCreation" } },
	spec: jobSpec(["sleep", String(holdSeconds)]),
});

const configMapObject = ({ name, namespace }: Pick<Delivery, "name" | "namespace">, data: Record<string, string>): LabObject => ({
	apiVersion: "v1", kind: "ConfigMap", metadata: { name, namespace }, data,
});

/** The files of one commit, under `path`. */
export function deliveryFiles(path: string, delivery: Delivery): GitEdit["files"] {
	if (!/^[a-z0-9-]+$/.test(delivery.marker)) throw new Error("the delivery marker is part of a shell command");
	const config = configMapObject({ name: `${delivery.name}-config`, namespace: delivery.namespace }, { marker: delivery.marker });
	return {
		[`${path}/workload.yaml`]: toYaml([config, deploymentObject(delivery)], delivery.owner),
		[`${path}/hook.yaml`]: delivery.mode === "hold" ? toYaml([holdHook(delivery)], delivery.owner) : null,
	};
}

/** One small object under `path`, for an Application with several sources. */
export function configFiles(path: string, { name, namespace, owner }: Pick<Delivery, "name" | "namespace" | "owner">) {
	return { [`${path}/config.yaml`]: toYaml([configMapObject({ name, namespace }, { marker: "extra" })], owner) } satisfies GitEdit["files"];
}

export function namespaceObject(name: string): LabObject {
	return { apiVersion: "v1", kind: "Namespace", metadata: { name } };
}

export type LabNames = { name: string; namespace: string; branch: string; path: string };
export type ArgoLabNames = LabNames & {
	/** The Application's own namespace. Another one than `argocd` must be allowed by its project. */
	applicationNamespace?: string;
	/** Defaults to the Application's name. Projects share one namespace, so namesakes need two. */
	project?: string;
	syncOptions?: string[];
	/** More paths make this a multi-source Application. */
	morePaths?: string[];
};

/** A project limited to one destination, and an Application that syncs only when asked. */
export function argoObjects({ name, namespace, branch, path, applicationNamespace = "argocd", project = name, syncOptions, morePaths = [] }: ArgoLabNames): LabObject[] {
	const [source, ...more] = [path, ...morePaths].map((entry) => ({ repoURL: gitRepositoryUrl, targetRevision: branch, path: entry }));
	return [
		{
			apiVersion: "argoproj.io/v1alpha1", kind: "AppProject", metadata: { name: project, namespace: "argocd" },
			spec: {
				sourceRepos: [gitRepositoryUrl],
				sourceNamespaces: [applicationNamespace],
				destinations: [{ namespace, server: "https://kubernetes.default.svc" }],
				clusterResourceWhitelist: [],
				namespaceResourceWhitelist: [{ group: "", kind: "ConfigMap" }, { group: "apps", kind: "Deployment" }, { group: "batch", kind: "Job" }],
			},
		},
		{
			// No resources finalizer: deleting the Application leaves its workload for the replaced-object case.
			apiVersion: "argoproj.io/v1alpha1", kind: "Application", metadata: { name, namespace: applicationNamespace },
			spec: {
				project,
				source: more.length ? undefined : source,
				sources: more.length ? [source, ...more] : undefined,
				destination: { server: "https://kubernetes.default.svc", namespace },
				syncPolicy: syncOptions && { syncOptions },
			},
		},
	];
}

type FluxLabNames = LabNames & { release: string };

export function fluxObjects({ name, namespace, branch, path }: LabNames): LabObject[] {
	return [
		{
			apiVersion: "source.toolkit.fluxcd.io/v1", kind: "GitRepository", metadata: { name, namespace: fluxNamespace },
			spec: { interval: "10m", timeout: "20s", url: gitHttpUrl, ref: { branch } },
		},
		{
			// `wait` makes Ready cover the workload. The long interval keeps timer reconciles out of the counts.
			apiVersion: "kustomize.toolkit.fluxcd.io/v1", kind: "Kustomization", metadata: { name, namespace: fluxNamespace },
			spec: { interval: "30m", timeout: "1m", prune: true, wait: true, path: `./${path}`, targetNamespace: namespace, sourceRef: { kind: "GitRepository", name } },
		},
	];
}

export function chartFiles(path: string, delivery: Delivery): GitEdit["files"] {
	return {
		[`${path}/Chart.yaml`]: stringify({ apiVersion: "v2", name: delivery.name, version: "0.1.0" }),
		[`${path}/templates/workload.yaml`]: toYaml([deploymentObject(delivery)], delivery.owner),
	};
}

export function helmReleaseObject({ release, namespace, name, path }: FluxLabNames): LabObject {
	return {
		apiVersion: "helm.toolkit.fluxcd.io/v2", kind: "HelmRelease", metadata: { name: release, namespace: fluxNamespace },
		spec: {
			interval: "30m", timeout: "40s", releaseName: release, targetNamespace: namespace, storageNamespace: namespace,
			// The source commit is part of the chart version, so a commit without a version change still upgrades.
			chart: { spec: { chart: `./${path}`, reconcileStrategy: "Revision", sourceRef: { kind: "GitRepository", name } } },
		},
	};
}

/** Without a namespace the grant covers the cluster. */
type OperatorGrant = { name: string; group: string; resources: string[]; verbs: string[]; resourceName?: string; namespace?: string };

/** A grant for the lab's restricted account that a spec can take away between review and execution. */
export function operatorObjects({ name, namespace, group, resources, verbs, resourceName }: OperatorGrant): LabObject[] {
	const apiVersion = "rbac.authorization.k8s.io/v1";
	const kind = namespace ? "Role" : "ClusterRole";
	const metadata = { name, namespace };
	return [
		{ apiVersion, kind, metadata, rules: [{ apiGroups: [group], resources, verbs, resourceNames: resourceName ? [resourceName] : undefined }] },
		{
			apiVersion, kind: `${kind}Binding`, metadata,
			roleRef: { apiGroup: "rbac.authorization.k8s.io", kind, name },
			subjects: [{ kind: "ServiceAccount", name: "restricted", namespace: "e2e-system" }],
		},
	];
}
