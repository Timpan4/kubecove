//! The KubeCove server with the chart's own arguments, a real API server and an OIDC provider.
import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import type { JsonObject } from "../../src/lib/types";
import type { KubecoveUser, KubecoveUsers, KubecoveUserUpdate, MyAccount } from "../../src/lib/account-types";
import { ADMIN_TOKEN, type ApiServer, type Certificates, freePort } from "./api-server";
import { chartValues, renderChart, serverArguments } from "./chart";
import type { FluxOperationState } from "../../src/lib/flux-operations-types";
import { closesSoon, refusal, serverClient } from "./client";
import { namespaceManifest } from "./cluster-checks";
import { checkRemovedDeviceClassApi } from "./fleet-checks";
import { checkPlans, reviewConfigMaps } from "./plan-checks";
import type { Person, startProvider } from "./provider";
import { checkRegisteredClusters } from "./registered-cluster-checks";
import { checkWorkspaces } from "./workspace-checks";

export interface Context {
	api: ApiServer;
	provider: ReturnType<typeof startProvider>;
	certificates: Certificates;
	directory: string;
	/** Holds etcd, kube-apiserver and kubectl. */
	assets: string;
	audience: string;
}

export const CONTEXT = "in-cluster";
const DEADLINE_MS = 20_000;
/** The built-in view role stays empty here: its rules are filled in by the controller manager. */
const GRANTS = `---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRole
metadata: { name: test-viewer }
rules: [{ apiGroups: ["", apps], resources: [namespaces, pods, configmaps, deployments], verbs: [get, list, watch] }]
---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRoleBinding
metadata: { name: test-developers }
roleRef: { apiGroup: rbac.authorization.k8s.io, kind: ClusterRole, name: test-viewer }
subjects:
  - { kind: Group, apiGroup: rbac.authorization.k8s.io, name: developers }
  - { kind: Group, apiGroup: rbac.authorization.k8s.io, name: "oidc:developers" }
  - { kind: User, apiGroup: rbac.authorization.k8s.io, name: "oidc:personal" }
---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRoleBinding
metadata: { name: test-oidc-admins }
roleRef: { apiGroup: rbac.authorization.k8s.io, kind: ClusterRole, name: cluster-admin }
subjects: [{ kind: Group, apiGroup: rbac.authorization.k8s.io, name: "test-admins" }]
`;

export async function launch(context: Context, namespace: string, replaceArgs: (args: string[]) => string[], values: string[]) {
	const { api, certificates, directory, provider } = context;
	const manifests = await renderChart(namespace, api.version, chartValues(provider.issuer, ...values));
	await api.apply(namespaceManifest(namespace) + manifests);
	const port = freePort();
	const origin = `https://localhost:${port}`;
	const home = join(directory, namespace);
	await mkdir(home, { mode: 0o700, recursive: true });
	await writeFile(join(home, "token"), await api.serviceAccountToken(namespace, "kubecove"), { mode: 0o600 });
	await writeFile(join(home, "config"), JSON.stringify({
		apiVersion: "v1", kind: "Config", "current-context": CONTEXT,
		clusters: [{ name: CONTEXT, cluster: { server: api.url, "certificate-authority": certificates.ca } }],
		contexts: [{ name: CONTEXT, context: { cluster: CONTEXT, user: "kubecove", namespace: "default" } }],
		users: [{ name: "kubecove", user: { tokenFile: join(home, "token") } }],
	}), { mode: 0o600 });
	const local = new Map([["--listen", `127.0.0.1:${port}`], ["--data-dir", join(home, "data")], ["--tls-cert", certificates.cert], ["--tls-key", certificates.key], ["--public-origin", origin]]);
	const args = replaceArgs(serverArguments(manifests).map((argument, index, all) => local.get(all[index - 1]) ?? argument));
	const child = Bun.spawn([process.env.KUBECOVE_SERVER_BINARY ?? "rust/server/target/debug/kubecove-server", ...args], {
		env: { PATH: process.env.PATH, HOME: home, XDG_CACHE_HOME: home, KUBECONFIG: join(home, "config"), SSL_CERT_FILE: certificates.ca },
		stdout: "ignore", stderr: "pipe",
	});
	const stderr = new Response(child.stderr).text();
	const tls = { ca: await Bun.file(certificates.ca).text() };
	const client = serverClient(origin, provider, tls);

	const until = Date.now() + DEADLINE_MS;
	while (child.exitCode === null && Date.now() < until) {
		if (await client.answers()) break;
		await Bun.sleep(100);
	}
	return {
		child, stderr,
		...client,
		async stop(): Promise<string> {
			child.kill();
			await child.exited;
			return stderr;
		},
	};
}

async function checkImpersonation(context: Context): Promise<string> {
	const { api } = context;
	const namespace = "srv-default";
	const users = `/apis/kubecove.io/v1alpha1/namespaces/${namespace}/users`;
	const server = await launch(context, namespace, (args) => args, []);
	try {
		assert.equal(server.child.exitCode, null, "the server starts with the chart's arguments");
		const anna: Person = { sub: "anna", name: "Same Name", groups: ["developers", "system:masters", " system:masters", "kubecove:viewers", "ünicode"] };
		const annaCookie = await server.signIn(anna);
		const session = await server.open(annaCookie);
		const account = await session.call<MyAccount>("get_my_account");
		assert.equal(account.route, "impersonation");
		assert.equal(account.kubernetesUsername, "kubecove:user");
		assert.deepEqual(account.kubernetesGroups, ["developers"]);
		assert.equal(account.user?.ignoredGroups.length, 4);
		assert.equal(account.hasVisibleAccess, true);
		assert.ok(account.user);
		await session.call("list_namespaces", { clusterContext: CONTEXT });

		const forged = { "Impersonate-User": "admin", "Impersonate-Group": "system:masters" };
		const listed = await session.raw("list_kubecove_users", {}, forged);
		assert.equal(listed.status >= 400, true, "forged impersonation headers grant nothing");

		// Same display name, different subject.
		const bo = await server.open(await server.signIn({ sub: "bo", name: "Same Name", groups: ["developers"] }));
		const boAccount = await bo.call<MyAccount>("get_my_account");
		assert.notEqual(boAccount.user?.userName, account.user.userName);
		const crossed = await server.post("/api/v1/invoke/get_my_account", {}, { Cookie: annaCookie, "X-Kubecove-Session": bo.resumeToken });
		assert.ok(crossed.status >= 400, "one person cannot use another's session");

		const nobody = await refusal(server, await server.signIn({ sub: "nobody", groups: [] }));
		assert.equal(nobody.reason, "noAccess");

		// An administrator signed in through KubeCove changes users as themselves.
		const admin = await server.open(await server.signIn({ sub: "admin", groups: ["test-admins"] }));
		if (Bun.semver.order(api.version, "1.38.0") >= 0) await checkRemovedDeviceClassApi(api, admin, session);
		const list = await admin.call<KubecoveUsers>("list_kubecove_users");
		const target = (name: string): KubecoveUser => {
			const found = list.users.find((candidate) => candidate.name === name);
			assert.ok(found, `${name} is listed`);
			return found;
		};
		assert.equal(list.canUpdate, true);
		assert.equal(target(nobody.user.userName).state, "waiting");
		const change = (user: KubecoveUser, kind: KubecoveUserUpdate["change"], confirmation = user.name) => admin.raw("update_kubecove_user", { update: { name: user.name, resourceVersion: user.resourceVersion, change: kind, confirmation } });
		const annaUser = target(account.user.userName);
		assert.ok((await change(annaUser, { kind: "block" }, "")).status >= 400, "a change needs its confirmation");
		const self = list.users.find((user) => user.isSelf);
		assert.ok(self && (await change(self, { kind: "block" })).status >= 400, "an admin cannot block themselves");

		const granted = await change(target(nobody.user.userName), { kind: "setGroups", groups: ["kubecove:viewers"] });
		assert.equal(granted.status, 200, await granted.clone().text());
		const { closed } = await session.connect();
		const blocked = await change(annaUser, { kind: "block" });
		assert.equal(blocked.status, 200, await blocked.clone().text());
		const frames = await closesSoon(closed, "blocking");
		assert.ok(frames.some((frame) => frame.includes("access_changed")), `the browser is told why: ${frames.join()}`);
		assert.ok((await session.raw("get_my_account", {})).status >= 400, "a blocked session answers no command");
		assert.equal((await refusal(server, annaCookie)).reason, "blocked");

		// Deleting the object ends the session. The next sign-in starts clean.
		const boSocket = await bo.connect();
		await api.request(ADMIN_TOKEN, "DELETE", `${users}/${boAccount.user?.userName}`);
		await closesSoon(boSocket.closed, "deleting the user");

		// signInsNotBefore revokes the sign-in itself, so the old cookie opens nothing.
		const camCookie = await server.signIn({ sub: "cam", groups: ["developers"] });
		const cam = await server.open(camCookie);
		const camSocket = await cam.connect();
		const camName = (await cam.call<MyAccount>("get_my_account")).user?.userName;
		await Bun.sleep(1_100);
		const cut: JsonObject = { spec: { signInsNotBefore: new Date().toISOString().replace(/\.\d+Z$/, "Z") } };
		assert.equal((await api.request(ADMIN_TOKEN, "PATCH", `${users}/${camName}`, cut)).status, 200);
		await closesSoon(camSocket.closed, "signInsNotBefore");
		assert.equal((await server.openSession(camCookie)).status, 401, "the old cookie is dead");

		// "Sign out everywhere" needs no Kubernetes permission and ends every device.
		const dee: Person = { sub: "dee", groups: ["developers"] };
		const [laptop, phone] = [await server.signIn(dee), await server.signIn(dee)];
		const phoneSession = await server.open(phone);
		const phoneSocket = await phoneSession.connect();
		assert.equal((await server.post("/api/v1/oidc/logout-everywhere", {}, { Cookie: laptop })).status, 200);
		await closesSoon(phoneSocket.closed, "sign out everywhere");
		assert.equal((await server.openSession(phone)).status, 401);
		return "server, impersonation: claims, isolation, forged headers, user management, block, delete, signInsNotBefore, sign out everywhere";
	} finally {
		await server.stop();
	}
}

async function checkOnboardingAndGroups(context: Context): Promise<string> {
	const namespace = "srv-onboard";
	const server = await launch(context, namespace, (args) => args, ["autoCreateUsers=false", "users.defaultGroup=developers", "impersonation.allowedGroups={developers}"]);
	try {
		const cookie = await server.signIn({ sub: "eve", groups: ["test-admins"] });
		const waiting = await refusal(server, cookie);
		assert.equal(waiting.reason, "userNotCreated");
		const { userName, issuer, subject } = waiting.user;
		const users = `/apis/kubecove.io/v1alpha1/namespaces/${namespace}/users`;
		const existing = await context.api.request(ADMIN_TOKEN, "GET", users);
		assert.ok(!existing.message.includes(userName), "nothing was created");
		const created = await context.api.request(ADMIN_TOKEN, "POST", users, { apiVersion: "kubecove.io/v1alpha1", kind: "User", metadata: { name: userName }, spec: { issuer, subject } });
		assert.equal(created.status, 201, created.message);
		const session = await server.open(cookie);
		const account = await session.call<MyAccount>("get_my_account");
		assert.deepEqual(account.kubernetesGroups, ["developers"]);
		assert.deepEqual(account.user?.ignoredGroups, [{ name: "test-admins", reason: "notAllowed" }]);
		return "server, onboarding: waiting screen, admin-created user, default group, allowlist filter";
	} finally {
		await server.stop();
	}
}

const FLUX_GROUP = "kustomize.toolkit.fluxcd.io";

/** Creates a Flux Kustomization and returns its UID. No controller runs, so nothing acts on it. */
async function createKustomization(api: ApiServer, namespace: string): Promise<string> {
	await api.apply(`---
apiVersion: apiextensions.k8s.io/v1
kind: CustomResourceDefinition
metadata: { name: kustomizations.${FLUX_GROUP} }
spec:
  group: ${FLUX_GROUP}
  names: { kind: Kustomization, listKind: KustomizationList, plural: kustomizations, singular: kustomization }
  scope: Namespaced
  versions: [{ name: v1, served: true, storage: true, schema: { openAPIV3Schema: { type: object, x-kubernetes-preserve-unknown-fields: true } } }]
`);
	const path = `/apis/${FLUX_GROUP}/v1`;
	const body = { apiVersion: `${FLUX_GROUP}/v1`, kind: "Kustomization", metadata: { name: "apps" }, spec: {} };
	const deadline = Date.now() + DEADLINE_MS;
	for (;;) {
		const listed = await api.request(ADMIN_TOKEN, "GET", path);
		if (listed.status === 200) {
			const created = await api.request(ADMIN_TOKEN, "POST", `${path}/namespaces/${namespace}/kustomizations`, body);
			if (created.status === 201) {
				const uid = /"uid":\s*"([^"]+)"/.exec(created.message)?.[1];
				assert.ok(uid, "the Kustomization has a UID");
				return uid;
			}
		}
		assert.ok(Date.now() < deadline, "the Kustomization API is served");
		await Bun.sleep(200);
	}
}

async function checkReadOnlyServer(context: Context): Promise<string[]> {
	if (Bun.semver.order(context.api.version, "1.36.0") < 0) return [];
	const server = await launch(context, "srv-ro", (args) => args, ["capabilities.readOnly=true"]);
	try {
		assert.equal(server.child.exitCode, null, "the read-only server passes its own self-check");
		const admin = await server.open(await server.signIn({ sub: "admin", groups: ["test-admins"] }));
		await admin.call("list_namespaces", { clusterContext: CONTEXT });
		const users = await admin.call<KubecoveUsers>("list_kubecove_users");
		assert.equal(users.canUpdate, false);
		assert.match(users.readOnlyReason ?? "", /read-only mode/);
		// The admin's own RBAC allows the patch, so only the cap can refuse it.
		const uid = await createKustomization(context.api, "srv-ro");
		const target = { clusterContext: CONTEXT, apiVersion: `${FLUX_GROUP}/v1`, kind: "Kustomization", namespace: "srv-ro", name: "apps", uid };
		const flux = await admin.call<FluxOperationState>("get_flux_operation_state", { request: { target } });
		assert.ok(flux.operations.length > 0, "the Kustomization has operations");
		for (const operation of flux.operations) {
			assert.equal(operation.available, false);
			assert.match(operation.permission.reason, /read-only mode/);
		}
		const plan = await reviewConfigMaps(admin, "srv-ro", ["plan-capped"]);
		assert.equal(plan.reviewId, undefined);
		assert.match(plan.items[0]?.reason ?? "", /read-only mode/);
	} finally {
		await server.stop();
	}
	// A leftover legacy grant removes the cap, so the server must not start with it.
	await context.api.apply(`---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRole
metadata: { name: test-legacy }
rules: [{ apiGroups: [""], resources: [groups], resourceNames: [some-group], verbs: [impersonate] }]
---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRoleBinding
metadata: { name: test-legacy }
roleRef: { apiGroup: rbac.authorization.k8s.io, kind: ClusterRole, name: test-legacy }
subjects: [{ kind: ServiceAccount, name: kubecove, namespace: srv-ro }]
`);
	await refusesToStart(context, "srv-ro", (args) => args, ["capabilities.readOnly=true"], /unconstrained `impersonate`/);
	return ["server, read-only: starts capped, explains the cap, refuses to start beside a legacy grant"];
}

async function refusesToStart(context: Context, namespace: string, replaceArgs: (args: string[]) => string[], values: string[], reason: RegExp) {
	const server = await launch(context, namespace, replaceArgs, values);
	const running = server.child.exitCode === null;
	const output = await server.stop();
	assert.ok(!running, "the server must not start");
	assert.match(output, reason);
}

async function checkRefusedStarts(context: Context): Promise<string> {
	await context.api.apply(`${namespaceManifest("srv-view")}---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRoleBinding
metadata: { name: kubecove-view }
roleRef: { apiGroup: rbac.authorization.k8s.io, kind: ClusterRole, name: test-viewer }
subjects: [{ kind: ServiceAccount, name: kubecove, namespace: srv-view }]
`);
	await refusesToStart(context, "srv-view", (args) => args, [], /can list pods/);
	await refusesToStart(context, "srv-mcp", (args) => [...args, "--mcp"], [], /--mcp cannot be combined/);
	return "server, startup: refuses the old view binding and --mcp";
}

async function checkForwardedTokens(context: Context): Promise<string> {
	const namespace = "srv-forward";
	const server = await launch(context, namespace, (args) => args, ["kubernetesAccess.mode=forwardToken", `kubernetesAccess.audience=${context.audience}`]);
	try {
		await assert.rejects(server.signIn({ sub: "wrong-audience" }), /sign-in finishes/, "the API server's audience is required");
		// A personal binding works without any group claim.
		const session = await server.open(await server.signIn({ sub: "personal", audience: context.audience }));
		const account = await session.call<MyAccount>("get_my_account");
		assert.equal(account.route, "forwardedToken");
		assert.equal(account.kubernetesUsername, "oidc:personal");
		await session.call("list_namespaces", { clusterContext: CONTEXT });
		const { closed } = await session.connect();
		const blocked = await context.api.request(ADMIN_TOKEN, "PATCH", `/apis/kubecove.io/v1alpha1/namespaces/${namespace}/users/${account.user?.userName}`, { spec: { blocked: true } });
		assert.equal(blocked.status, 200, blocked.message);
		await closesSoon(closed, "blocking on the forwarded route");
		return "server, forwarded tokens: Kubernetes names the user, personal bindings work, blocking ends sessions";
	} finally {
		await server.stop();
	}
}

export async function checkServer(context: Context): Promise<string[]> {
	await context.api.apply(GRANTS);
	const checks = [checkImpersonation, checkOnboardingAndGroups, checkForwardedTokens, checkRefusedStarts, checkReadOnlyServer, checkWorkspaces, checkRegisteredClusters, checkPlans];
	return (await Promise.all(checks.map((check) => check(context)))).flat();
}
