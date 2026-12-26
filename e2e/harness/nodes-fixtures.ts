import type { JsonObject } from "../../src/lib/types";
import { type LabObject, markOwned } from "./lab-owner";
import { operatorObjects } from "./recovery-fixtures";
import type { Lab } from "./recovery-session";

export const busybox = "busybox:1.38.0@sha256:fd7dc98638c8e305f4dc34e979f1c0fdfdcaeb0fbf8fcff77ae834b6da3d7e6e";
/** Holds one static binary: no shell, no tar and no other helper. */
export const distroless = "registry.k8s.io/pause:3.10.1@sha256:278fb9dbcca9518083ad1e11276933a2e96f23de604a3a08cc3c80002767d24c";

const locked = { allowPrivilegeEscalation: false, capabilities: { drop: ["ALL"] } };
const podSecurity = { runAsNonRoot: true, runAsUser: 65534, runAsGroup: 65534, seccompProfile: { type: "RuntimeDefault" } };

type PodOptions = {
	image?: string;
	/** Absent keeps the image's own entrypoint. */
	command?: string[] | null;
	/** An `emptyDir` at /data, with an optional size limit. */
	data?: { sizeLimit?: string };
};

function podSpec({ image = busybox, command = ["sleep", "86400"], data }: PodOptions): JsonObject {
	return {
		automountServiceAccountToken: false, terminationGracePeriodSeconds: 1, securityContext: { ...podSecurity, fsGroup: 65534 },
		containers: [{
			name: "app", image, securityContext: locked, command: command ?? undefined,
			resources: { requests: { cpu: "5m", memory: "8Mi" }, limits: { cpu: "500m", memory: "64Mi" } },
			volumeMounts: data && [{ name: "data", mountPath: "/data" }],
		}],
		volumes: data && [{ name: "data", emptyDir: { sizeLimit: data.sizeLimit } }],
	};
}

type Place = { name: string; namespace: string };
const labelsOf = (name: string) => ({ "app.kubernetes.io/name": name });

export const podObject = ({ name, namespace, ...options }: Place & PodOptions): LabObject => ({
	apiVersion: "v1", kind: "Pod", metadata: { name, namespace, labels: labelsOf(name) }, spec: { ...podSpec(options), restartPolicy: "Never" },
});

export const workloadObject = ({ name, namespace, replicas = 1, ...options }: Place & PodOptions & { replicas?: number }): LabObject => ({
	apiVersion: "apps/v1", kind: "Deployment", metadata: { name, namespace },
	spec: { replicas, selector: { matchLabels: labelsOf(name) }, template: { metadata: { labels: labelsOf(name) }, spec: podSpec(options) } },
});

/** Its Pod comes back under the same name with another UID. */
export const statefulObject = ({ name, namespace, ...options }: Place & PodOptions): LabObject => ({
	apiVersion: "apps/v1", kind: "StatefulSet", metadata: { name, namespace },
	spec: { serviceName: name, replicas: 1, selector: { matchLabels: labelsOf(name) }, template: { metadata: { labels: labelsOf(name) }, spec: podSpec(options) } },
});

/** Refuses every eviction of the named workload's Pods. */
export const budgetObject = ({ name, namespace }: Place): LabObject => ({
	apiVersion: "policy/v1", kind: "PodDisruptionBudget", metadata: { name, namespace },
	spec: { maxUnavailable: 0, selector: { matchLabels: labelsOf(name) } },
});

export const configObject = ({ name, namespace }: Place, value: string): LabObject => ({
	apiVersion: "v1", kind: "ConfigMap", metadata: { name, namespace }, data: { value },
});

type AdmissionRule = { resource: string; operation: "UPDATE" | "CONNECT"; message: string };

/** Refuses one operation on Pods in one namespace, whoever asks. */
export function admissionRule(name: string, namespace: string, { resource, operation, message }: AdmissionRule): LabObject[] {
	const apiVersion = "admissionregistration.k8s.io/v1";
	return [
		{
			apiVersion, kind: "ValidatingAdmissionPolicy", metadata: { name },
			spec: {
				failurePolicy: "Fail",
				matchConstraints: { resourceRules: [{ apiGroups: [""], apiVersions: ["v1"], operations: [operation], resources: [resource] }] },
				validations: [{ expression: "false", message }],
			},
		},
		{
			apiVersion, kind: "ValidatingAdmissionPolicyBinding", metadata: { name },
			spec: { policyName: name, validationActions: ["Deny"], matchResources: { namespaceSelector: { matchLabels: { "kubernetes.io/metadata.name": namespace } } } },
		},
	];
}

/** A file as a user would pick it. The objects carry the run's marker, so cleanup accepts them. */
export const manifestFile = (path: string, objects: LabObject[], owner: string) => ({ path, content: objects.map((object) => JSON.stringify(markOwned(object, owner), null, 2)).join("\n---\n") });

/** Grants the restricted account one namespace. Returns how to take the grant away. */
export async function grant(lab: Lab, name: string, namespace: string, rule: { group: string; resource: string; verbs: string[] }) {
	const { group, resource, verbs } = rule;
	await lab.create(operatorObjects({ name, namespace, group, resources: [resource], verbs }));
	const [parent, subresource] = resource.split("/");
	const permission = group ? `${parent}.${group}` : parent;
	const wait = async (expected: boolean) => { for (const verb of verbs) await lab.allowed(verb, permission, namespace, expected, subresource); };
	await wait(true);
	return async () => {
		await lab.remove({ kind: "rolebinding", name, namespace });
		await wait(false);
	};
}
