//! What Kubernetes itself enforces for each chart profile (ADR 0039), without KubeCove's code.
import assert from "node:assert/strict";
import type { JsonObject } from "../../src/lib/types";
import { ADMIN_TOKEN, type ApiServer, type Impersonated } from "./api-server";
import { chartValues, renderChart } from "./chart";

const ISSUER = "https://id.example.com/";
const USERS = (namespace: string) => `/apis/kubecove.io/v1alpha1/namespaces/${namespace}/users`;
const userName = (digit: string) => `u-${digit.repeat(32)}`;
export const namespaceManifest = (name: string) => `---\napiVersion: v1\nkind: Namespace\nmetadata:\n  name: ${name}\n`;

function user(name: string, spec: JsonObject = {}): JsonObject {
	return { apiVersion: "kubecove.io/v1alpha1", kind: "User", metadata: { name }, spec: { issuer: ISSUER, subject: name, ...spec } };
}

const configMap = (name: string): JsonObject => ({ apiVersion: "v1", kind: "ConfigMap", metadata: { name } });
const CLUSTER_ADMIN: Impersonated = { user: "kubecove:user", groups: ["test-admins"], subject: "s" };
const SHARED = `---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRoleBinding
metadata: { name: test-admins }
roleRef: { apiGroup: rbac.authorization.k8s.io, kind: ClusterRole, name: cluster-admin }
subjects: [{ kind: Group, apiGroup: rbac.authorization.k8s.io, name: test-admins }]
---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRole
metadata: { name: test-user-editor }
rules:
  - { apiGroups: [kubecove.io], resources: [users], verbs: ["*"] }
  - { apiGroups: [""], resources: [groups], resourceNames: ["kubecove:viewers"], verbs: [impersonate] }
---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRoleBinding
metadata: { name: test-user-editor }
roleRef: { apiGroup: rbac.authorization.k8s.io, kind: ClusterRole, name: test-user-editor }
subjects: [{ kind: User, apiGroup: rbac.authorization.k8s.io, name: editor }]
`;

type Expected = "allowed" | "forbidden" | "invalid";
/** `invalid` covers schema and policy refusals that are not Forbidden. */
async function expectResult(api: ApiServer, expected: Expected, what: string, token: string, method: string, path: string, body?: JsonObject, as?: Impersonated) {
	const { status, message } = await api.request(token, method, path, body, as);
	const matches = expected === "allowed" ? status < 300 : expected === "forbidden" ? status === 403 : status === 422;
	assert.ok(matches, `${what}: expected ${expected}, got ${status} ${message.slice(0, 400)}`);
}

/** Policies start to apply shortly after they are created. */
async function waitForPolicies(api: ApiServer, token: string, namespace: string) {
	for (let attempt = 0; attempt < 100; attempt++) {
		const refused = await api.request(token, "POST", `${USERS(namespace)}?dryRun=All`, user(userName("f"), { blocked: true }));
		if (refused.status === 403) return;
		await Bun.sleep(200);
	}
	throw new Error("the admission policies never applied");
}

export async function checkDefaultProfile(api: ApiServer): Promise<string[]> {
	const namespace = "kc-default";
	await api.apply(namespaceManifest(namespace) + SHARED);
	await api.apply(await renderChart(namespace, api.version, chartValues(ISSUER)));
	const token = await api.serviceAccountToken(namespace, "kubecove");
	await waitForPolicies(api, token, namespace);
	const users = USERS(namespace);
	const check = expectResult.bind(null, api);

	for (const resource of ["pods", "configmaps", "secrets"]) {
		await check("forbidden", `KubeCove's account lists ${resource}`, token, "GET", `/api/v1/namespaces/${namespace}/${resource}`);
	}
	await check("allowed", "an impersonated group's own RBAC applies", token, "GET", "/api/v1/secrets", undefined, CLUSTER_ADMIN);
	await check("forbidden", "a group without bindings", token, "GET", "/api/v1/pods", undefined, { user: "kubecove:user", groups: ["nobody"] });

	await check("allowed", "auto-create with identity only", token, "POST", users, user(userName("a")));
	await check("forbidden", "auto-create with a block state", token, "POST", users, user(userName("b"), { blocked: false }));
	await check("forbidden", "auto-create with groups", token, "POST", users, user(userName("b"), { groups: ["kubecove:viewers"] }));
	await check("forbidden", "KubeCove's account patches spec", token, "PATCH", `${users}/${userName("a")}`, { spec: { blocked: true } });
	await check("forbidden", "KubeCove's account deletes a user", token, "DELETE", `${users}/${userName("a")}`);
	await check("allowed", "KubeCove's account stamps status", token, "PATCH", `${users}/${userName("a")}/status`, { status: { displayName: "A", lastSignInTime: "2026-12-24T08:00:00Z" } });

	await check("invalid", "a name that is not a user hash", ADMIN_TOKEN, "POST", users, user("anna"));
	for (const name of ["system:admin", "System:admin", "kubecove:user", " anna", "anna ", "änna"]) {
		await check("invalid", `kubernetesUsername ${JSON.stringify(name)}`, ADMIN_TOKEN, "POST", users, user(userName("c"), { kubernetesUsername: name }));
	}
	for (const group of ["system:masters", "viewers", "kubecove:", "kubecove: x", "Kubecove:x"]) {
		await check("invalid", `group ${JSON.stringify(group)}`, ADMIN_TOKEN, "POST", users, user(userName("c"), { groups: [group] }));
	}
	await check("invalid", "a changed issuer", ADMIN_TOKEN, "PATCH", `${users}/${userName("a")}`, { spec: { issuer: "https://other.example.com/" } });
	await check("invalid", "a changed subject", ADMIN_TOKEN, "PATCH", `${users}/${userName("a")}`, { spec: { subject: "other" } });

	const editor: Impersonated = { user: "editor" };
	const target = `${users}/${userName("a")}`;
	const edit = (spec: JsonObject) => [ADMIN_TOKEN, "PATCH", target, { spec }, editor] as const;
	await check("allowed", "an editor blocks", ...edit({ blocked: true }));
	await check("allowed", "an editor adds a group they may impersonate", ...edit({ groups: ["kubecove:viewers"] }));
	await check("forbidden", "an editor adds another group", ...edit({ groups: ["kubecove:viewers", "kubecove:admins"] }));
	await check("forbidden", "an editor sets a username", ...edit({ kubernetesUsername: "alex" }));
	await check("forbidden", "an editor creates a privileged user", ADMIN_TOKEN, "POST", users, user(userName("d"), { groups: ["kubecove:admins"] }), editor);
	// Sixteen authorizer checks must fit the policy's CEL cost budget.
	const sixteen = Array.from({ length: 16 }, (_, index) => `kubecove:team-${index}`);
	await check("allowed", "an admin sets a username and sixteen groups", ADMIN_TOKEN, "PATCH", target, { spec: { kubernetesUsername: "alex", groups: sixteen } });
	await check("invalid", "seventeen groups", ADMIN_TOKEN, "PATCH", target, { spec: { groups: [...sixteen, "kubecove:team-16"] } });
	await check("allowed", "an editor unblocks without touching privileged values", ...edit({ blocked: null }));
	await check("forbidden", "an editor adds one group after fifteen kept ones", ...edit({ groups: [...sixteen.slice(0, 15), "kubecove:admins"] }));
	return ["default profile: no workload access, broad impersonation, auto-create allowlist, schema, escalation guard"];
}

export async function checkAllowlistProfile(api: ApiServer): Promise<string[]> {
	const namespace = "kc-allow";
	await api.apply(namespaceManifest(namespace));
	await api.apply(await renderChart(namespace, api.version, chartValues(ISSUER, "impersonation.allowedGroups={test-admins}", "autoCreateUsers=false")));
	const token = await api.serviceAccountToken(namespace, "kubecove");
	const check = expectResult.bind(null, api);
	const namespaces = "/api/v1/namespaces";
	await check("allowed", "a listed group", token, "GET", namespaces, undefined, CLUSTER_ADMIN);
	await check("forbidden", "an unlisted group", token, "GET", namespaces, undefined, { user: "kubecove:user", groups: ["other"] });
	await check("forbidden", "system:masters", token, "GET", namespaces, undefined, { user: "kubecove:user", groups: ["system:masters"] });
	await check("forbidden", "an unlisted username", token, "GET", namespaces, undefined, { user: "alex" });
	await check("forbidden", "creation while autoCreateUsers is off", token, "POST", USERS(namespace), user(userName("a")));

	const onlyUsers = "kc-allow-users";
	await api.apply(namespaceManifest(onlyUsers));
	await api.apply(await renderChart(onlyUsers, api.version, chartValues(ISSUER, "impersonation.allowedUsers={alex}")));
	const usersToken = await api.serviceAccountToken(onlyUsers, "kubecove");
	await check("forbidden", "any group when only users are listed", usersToken, "GET", namespaces, undefined, { user: "alex", groups: ["test-admins"] });
	await check("forbidden", "a system user when only users are listed", usersToken, "GET", namespaces, undefined, { user: "system:admin" });
	return ["allowlist profile: unlisted groups and usernames refused, no creation when autoCreateUsers is off"];
}

export async function checkReadOnlyProfile(api: ApiServer): Promise<string[]> {
	if (Bun.semver.order(api.version, "1.36.0") < 0) {
		await assert.rejects(renderChart("kc-ro", api.version, chartValues(ISSUER, "capabilities.readOnly=true")), /constrained impersonation/);
		return ["read-only profile: the chart refuses this Kubernetes version"];
	}
	const namespace = "kc-ro";
	await api.apply(namespaceManifest(namespace) + namespaceManifest("dev"));
	await api.apply(await renderChart(namespace, api.version, chartValues(ISSUER, "capabilities.readOnly=true", "capabilities.writes.namespaces={dev}")));
	const token = await api.serviceAccountToken(namespace, "kubecove");
	const check = expectResult.bind(null, api);
	const as = (expected: Expected, what: string, method: string, path: string, body?: JsonObject) => check(expected, `read-only: ${what}`, token, method, path, body, CLUSTER_ADMIN);
	for (const path of ["/api/v1/pods", "/api/v1/nodes", "/apis/apps/v1/deployments", "/apis/rbac.authorization.k8s.io/v1/clusterroles", "/api", "/apis", "/openapi/v3", "/version", USERS(namespace)]) {
		await as("allowed", `GET ${path}`, "GET", path);
	}
	const review: JsonObject = { apiVersion: "authorization.k8s.io/v1", kind: "SelfSubjectAccessReview", spec: { resourceAttributes: { verb: "list", resource: "pods" } } };
	await as("allowed", "access reviews", "POST", "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews", review);
	for (const path of ["/api/v1/secrets", "/api/v1/namespaces/default/secrets/x", "/api/v1/namespaces/default/pods/x/exec?command=id&stdout=true", "/api/v1/namespaces/default/pods/x/attach", "/api/v1/namespaces/default/pods/x/portforward", "/api/v1/nodes/x/proxy/metrics", "/api/v1/namespaces/default/services/x/proxy/", "/api/v1/namespaces/dev/pods/x/exec?command=id&stdout=true"]) {
		await as("forbidden", `GET ${path}`, "GET", path);
	}
	await as("forbidden", "creating outside the listed namespaces", "POST", "/api/v1/namespaces/default/configmaps", configMap("x"));
	await as("forbidden", "creating a cluster role binding", "POST", "/apis/rbac.authorization.k8s.io/v1/clusterrolebindings", { metadata: { name: "x" }, roleRef: { apiGroup: "rbac.authorization.k8s.io", kind: "ClusterRole", name: "view" } });
	await as("forbidden", "managing users", "POST", USERS(namespace), user(userName("a")));
	await as("forbidden", "a service account token", "POST", "/api/v1/namespaces/dev/serviceaccounts/default/token", { apiVersion: "authentication.k8s.io/v1", kind: "TokenRequest", spec: {} });
	await as("forbidden", "writing Secrets in a listed namespace", "POST", "/api/v1/namespaces/dev/secrets", { metadata: { name: "x" } });
	await as("allowed", "creating in a listed namespace", "POST", "/api/v1/namespaces/dev/configmaps", configMap("x"));
	await as("allowed", "deleting in a listed namespace", "DELETE", "/api/v1/namespaces/dev/configmaps/x");
	await check("forbidden", "read-only: system:masters", token, "GET", "/api/v1/namespaces", undefined, { user: "kubecove:user", groups: ["system:masters"] });

	const open = "kc-ro-open";
	await api.apply(namespaceManifest(open));
	await api.apply(await renderChart(open, api.version, chartValues(ISSUER, "capabilities.readOnly=true", "capabilities.secrets=true", "capabilities.exec=true", "capabilities.userManagement=true")));
	const openToken = await api.serviceAccountToken(open, "kubecove");
	await check("allowed", "read-only with secrets", openToken, "GET", "/api/v1/secrets", undefined, CLUSTER_ADMIN);
	await check("forbidden", "read-only with secrets still refuses changes", openToken, "POST", "/api/v1/namespaces/default/secrets", { metadata: { name: "x" } }, CLUSTER_ADMIN);
	const exec = await api.request(openToken, "GET", "/api/v1/namespaces/default/pods/missing/exec?command=id&stdout=true", undefined, CLUSTER_ADMIN);
	assert.equal(exec.status, 404, "exec passes authorization and then finds no pod");
	await check("allowed", "read-only with user management creates", openToken, "POST", USERS(open), user(userName("a")), CLUSTER_ADMIN);
	await check("allowed", "read-only with user management blocks", openToken, "PATCH", `${USERS(open)}/${userName("a")}`, { spec: { blocked: true } }, CLUSTER_ADMIN);
	await check("forbidden", "user management stays in KubeCove's namespace", openToken, "POST", USERS("dev"), user(userName("a")), CLUSTER_ADMIN);
	return ["read-only profile: a cluster-admin stays capped to reads, with working exceptions"];
}
