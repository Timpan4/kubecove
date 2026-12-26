import { fluxNamespace } from "./flux";
import { gitHttpUrl } from "./git-http";
import { gitRepositoryUrl } from "./lab";
import type { JsonObject } from "../../src/lib/types";
import type { LabObject } from "./lab-owner";
import { configFiles } from "./recovery-fixtures";

export const applicationKind = "application.v1alpha1.argoproj.io";
export const localCluster = "https://kubernetes.default.svc";

/** Copies of the lab's repository that one spec can break, and one address that always asks for a password. */
export const repositoryUrls = (name: string) => ({
	argo: gitRepositoryUrl.replace("fixtures.git", `${name}.git`),
	http: gitHttpUrl.replace("fixtures.git", `${name}.git`),
});
export const deniedRepository = repositoryUrls("denied").http;

export function tenantProject(name: string, sourceRepos: string[], namespaces: string[], destination: Record<string, string> = { server: localCluster }): LabObject {
	return {
		apiVersion: "argoproj.io/v1alpha1", kind: "AppProject", metadata: { name, namespace: "argocd" },
		spec: {
			sourceRepos, destinations: namespaces.map((namespace) => ({ ...destination, namespace })), clusterResourceWhitelist: [],
			namespaceResourceWhitelist: [{ group: "", kind: "ConfigMap" }, { group: "apps", kind: "Deployment" }],
		},
	};
}

type Source = { repoURL: string; branch: string; path: string };
const automated = { automated: { prune: true, selfHeal: true } };

export function tenantApplication(name: string, project: string, { repoURL, branch, path }: Source, destination: Record<string, string>): LabObject {
	return {
		apiVersion: "argoproj.io/v1alpha1", kind: "Application", metadata: { name, namespace: "argocd" },
		spec: { project, source: { repoURL, targetRevision: branch, path }, destination, syncPolicy: automated },
	};
}

type TenantSet = {
	project: string; branch: string; generators: JsonObject[];
	/** The shared value. It reaches every child through the template. */
	tier: string;
	/** False generates Applications that deliver nothing. */
	sync?: boolean;
};

export function tenantSet(name: string, { project, branch, generators, tier, sync = true }: TenantSet): LabObject {
	return {
		apiVersion: "argoproj.io/v1alpha1", kind: "ApplicationSet", metadata: { name, namespace: "argocd" },
		spec: {
			goTemplate: true, goTemplateOptions: ["missingkey=error"], generators,
			template: {
				metadata: { name: `${name}-{{ .name }}` },
				spec: {
					project,
					source: { repoURL: gitRepositoryUrl, targetRevision: branch, path: "tenants/{{ .name }}", kustomize: { commonAnnotations: { "e2e.kubecove.io/tier": tier } } },
					destination: { server: localCluster, namespace: `${project}-{{ .name }}` }, syncPolicy: sync ? automated : undefined,
				},
			},
		},
	};
}

export function gitSource(name: string, url: string, branch: string): LabObject {
	return { apiVersion: "source.toolkit.fluxcd.io/v1", kind: "GitRepository", metadata: { name, namespace: fluxNamespace }, spec: { interval: "10m", timeout: "20s", url, ref: { branch } } };
}

export function tenantKustomization(name: string, { namespace = fluxNamespace, source, path, targetNamespace }: { namespace?: string; source: string; path: string; targetNamespace: string }): LabObject {
	return {
		apiVersion: "kustomize.toolkit.fluxcd.io/v1", kind: "Kustomization", metadata: { name, namespace },
		spec: { interval: "30m", retryInterval: "10s", timeout: "30s", prune: true, path: `./${path}`, targetNamespace, sourceRef: { kind: "GitRepository", name: source, namespace: fluxNamespace } },
	};
}

/**
 * Refuses updates of one named object, so a Plan fails at that object after its review and its start check succeeded.
 * Dry runs pass, except one that sets the interval to `probe`. With it a spec sees that the policy works.
 */
export function refuseUpdates(name: string, { group, version, resource, object, probe }: { group: string; version: string; resource: string; object: string; probe: string }): LabObject[] {
	const apiVersion = "admissionregistration.k8s.io/v1";
	return [
		{
			apiVersion, kind: "ValidatingAdmissionPolicy", metadata: { name },
			spec: {
				failurePolicy: "Fail",
				matchConstraints: { resourceRules: [{ apiGroups: [group], apiVersions: [version], operations: ["UPDATE"], resources: [resource] }] },
				// Controllers keep writing their finalizers and annotations.
				matchConditions: [{ name: "spec-of-one-object", expression: `object.metadata.name == '${object}' && object.spec != oldObject.spec && (!(has(request.dryRun) && request.dryRun) || object.spec.interval == '${probe}')` }],
				validations: [{ expression: "false", message: "the lab refuses this update" }],
			},
		},
		{ apiVersion, kind: "ValidatingAdmissionPolicyBinding", metadata: { name }, spec: { policyName: name, validationActions: ["Deny"] } },
	];
}

/** One directory for each tenant. Git file generators read `tenant.json`, and both controllers build the kustomization. */
export function tenantFiles(tenant: string, namespace: string, owner: string) {
	return {
		...configFiles(`tenants/${tenant}`, { name: `tenant-${tenant}`, namespace, owner }),
		[`tenants/${tenant}/kustomization.yaml`]: "resources: [config.yaml]\n",
		[`tenants/${tenant}/tenant.json`]: JSON.stringify({ name: tenant }),
	};
}
