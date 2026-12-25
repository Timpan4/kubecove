//! Two real API servers: people who sign in to one KubeCove server work in a registered cluster.
import assert from "node:assert/strict";
import { mkdir } from "node:fs/promises";
import { join } from "node:path";
import type { MyAccount } from "../../src/lib/account-types";
import type { JsonObject } from "../../src/lib/types";
import { ADMIN_TOKEN, type ApiServer, createCertificates, startApiServer } from "./api-server";
import { chartValues, renderChart } from "./chart";
import { closesSoon } from "./client";
import { namespaceManifest } from "./cluster-checks";
import { type Context, CONTEXT, launch } from "./server-checks";

const NAMESPACE = "srv-clusters";
const CLUSTERS = `/apis/kubecove.io/v1alpha1/namespaces/${NAMESPACE}/clusters`;
/** The server reads registrations every 30 seconds. */
const REFRESH_MS = 45_000;
const REMOTE_GRANTS = `${namespaceManifest("only-remote")}---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRole
metadata: { name: test-viewer }
rules: [{ apiGroups: [""], resources: [namespaces, pods], verbs: [get, list, watch] }]
---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRoleBinding
metadata: { name: test-developers }
roleRef: { apiGroup: rbac.authorization.k8s.io, kind: ClusterRole, name: test-viewer }
subjects: [{ kind: Group, apiGroup: rbac.authorization.k8s.io, name: developers }]
`;
const EDITOR = `---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRole
metadata: { name: test-cluster-editor }
rules: [{ apiGroups: [kubecove.io], resources: [clusters], verbs: ["*"] }]
---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRoleBinding
metadata: { name: test-cluster-editor }
roleRef: { apiGroup: rbac.authorization.k8s.io, kind: ClusterRole, name: test-cluster-editor }
subjects: [{ kind: User, apiGroup: rbac.authorization.k8s.io, name: cluster-editor }]
`;

function cluster(name: string, server: string, certificateAuthority: string, credentialsSecret: string, more: JsonObject = {}): JsonObject {
	return { apiVersion: "kubecove.io/v1alpha1", kind: "Cluster", metadata: { name }, spec: { server, certificateAuthority, credentialsSecret, ...more } };
}

async function until(what: string, check: () => Promise<boolean>): Promise<void> {
	const deadline = Date.now() + REFRESH_MS;
	while (!await check()) {
		assert.ok(Date.now() < deadline, `timed out waiting for ${what}`);
		await Bun.sleep(200);
	}
}

/** Creates `body` once the new definition and its admission policy apply. */
async function create(api: ApiServer, path: string, body: JsonObject): Promise<void> {
	await until(`creating ${path}`, async () => (await api.request(ADMIN_TOKEN, "POST", path, body)).status === 201);
}

async function checkRegistrationRules(api: ApiServer, server: string, ca: string): Promise<void> {
	const post = (body: JsonObject, as?: string) => api.request(ADMIN_TOKEN, "POST", `${CLUSTERS}?dryRun=All`, body, as === undefined ? undefined : { user: as });
	// The editor's role allows the write, so only the policy can refuse it.
	await until("the credential policy", async () => {
		const refused = await post(cluster("probe", server, ca, "remote"), "cluster-editor");
		return refused.status === 403 && /get permission on the Secret/.test(refused.message ?? "");
	});
	assert.equal((await post(cluster("probe", server, ca, "remote"))).status, 201);
	for (const [what, spec] of Object.entries<JsonObject>({
		"plain HTTP": { server: "http://127.0.0.1:1" },
		"credentials in the URL": { server: "https://user:pass@127.0.0.1" },
		"a file path as authority": { certificateAuthority: "/etc/ca.crt" },
	})) {
		assert.equal((await post(cluster("probe", server, ca, "remote", spec))).status, 422, what);
	}
}

export async function checkRegisteredClusters(context: Context): Promise<string> {
	const { api, provider, directory, audience } = context;
	const remoteDirectory = join(directory, "remote");
	await mkdir(remoteDirectory, { recursive: true });
	// Its own authority, so trust in one cluster says nothing about the other.
	const certificates = await createCertificates(remoteDirectory);
	const remote = await startApiServer(context.assets, join(remoteDirectory, "api"), certificates, { issuer: provider.issuer, audience, ca: context.certificates.ca });
	try {
		const ca = await Bun.file(certificates.ca).text();
		const homeCa = await Bun.file(context.certificates.ca).text();
		const remoteAccount = await installRemoteAccount(remote, "kubecove-access");
		const narrowAccount = await installRemoteAccount(remote, "kubecove-narrow", "impersonation.allowedGroups={other}");
		const values = ["registeredClusters.credentialSecrets={remote,leaky,rejected,narrow,absent}"];
		await api.apply(namespaceManifest(NAMESPACE) + await renderChart(NAMESPACE, api.version, chartValues(provider.issuer, ...values)) + EDITOR);
		const secret = (name: string, token: string) => create(api, `/api/v1/namespaces/${NAMESPACE}/secrets`, { apiVersion: "v1", kind: "Secret", metadata: { name }, stringData: { token } });
		await Promise.all([secret("remote", remoteAccount), secret("leaky", ADMIN_TOKEN), secret("rejected", "not-a-known-token"), secret("narrow", narrowAccount), secret("unlisted", remoteAccount), checkRegistrationRules(api, remote.url, ca)]);
		for (const registration of [
			cluster("remote", remote.url, ca, "remote"),
			cluster("leaving", remote.url, ca, "remote"),
			cluster("leaky", remote.url, ca, "leaky"),
			cluster("rejected", remote.url, ca, "rejected"),
			cluster("narrow", remote.url, ca, "narrow"),
			cluster("absent", remote.url, ca, "absent"),
			cluster("unlisted", remote.url, ca, "unlisted"),
			cluster("untrusted", remote.url, homeCa, "remote"),
			cluster(CONTEXT, remote.url, ca, "remote"),
		]) await create(api, CLUSTERS, registration);

		const own = await api.serviceAccountToken(NAMESPACE, "kubecove");
		const secrets = `/api/v1/namespaces/${NAMESPACE}/secrets`;
		assert.equal((await api.request(own, "GET", `${secrets}/remote`)).status, 200);
		assert.equal((await api.request(own, "GET", `${secrets}/unlisted`)).status, 403, "only the listed Secrets");
		assert.equal((await api.request(own, "GET", secrets)).status, 403, "no list of Secrets");

		const server = await launch(context, NAMESPACE, (args) => args, values);
		let output = "";
		try {
			assert.equal(server.child.exitCode, null, "the server starts");
			const signIn = async (sub: string) => server.open(await server.signIn({ sub, groups: ["developers"] }));
			const [anna, bo] = [await signIn("anna"), await signIn("bo")];
			type Session = typeof anna;
			const namespaces = (session: Session, clusterContext: string) => session.raw("list_namespaces", { clusterContext });
			const account = (session: Session, clusterContext: string) => session.call<MyAccount>("get_my_account", { clusterContext });

			await until("the registered cluster", async () => (await namespaces(anna, "remote")).status === 200);
			assert.match(await (await namespaces(anna, "remote")).text(), /only-remote/);
			assert.doesNotMatch(await (await namespaces(anna, CONTEXT)).text(), /only-remote/, "a registration cannot replace KubeCove's own cluster");
			assert.equal((await namespaces(bo, "leaving")).status, 200);
			const listed = (await anna.call<{ name: string }[]>("list_kube_contexts", {})).map(({ name }) => name);
			assert.deepEqual(listed, [CONTEXT, "absent", "leaky", "leaving", "narrow", "rejected", "remote", "unlisted", "untrusted"]);
			for (const [name, reason] of [
				["leaky", /can list pods/],
				["rejected", /does not accept the credential/],
				["narrow", /may not impersonate every user and group/],
				["absent", /cannot read its credentials Secret absent/],
				["unlisted", /cannot read its credentials Secret unlisted/],
				["untrusted", /certificate does not match/],
				["unknown", /failed to load current context/],
			] as const) {
				const refused = await namespaces(anna, name);
				assert.ok(refused.status >= 400, `${name} is refused`);
				assert.match(await refused.text(), reason);
			}

			// KubeCove's admin assigns a group. It counts in the other cluster only once that asks for it.
			const user = (await account(anna, CONTEXT)).user?.userName;
			const socket = await anna.connect();
			const assigned = await api.request(ADMIN_TOKEN, "PATCH", `/apis/kubecove.io/v1alpha1/namespaces/${NAMESPACE}/users/${user}`, { spec: { groups: ["kubecove:viewers"] } });
			assert.equal(assigned.status, 200, assigned.message);
			await closesSoon(socket.closed, "assigning a group");
			const again = await signIn("anna");
			assert.deepEqual((await account(again, CONTEXT)).kubernetesGroups, ["developers", "kubecove:viewers"]);
			assert.deepEqual((await account(again, "remote")).kubernetesGroups, ["developers"]);

			// Changing or deleting a registration ends the sessions that used it, and no others.
			await namespaces(again, "remote");
			const unrelated = await signIn("cam");
			const unrelatedSocket = await unrelated.connect();
			let unrelatedClosed = false;
			void unrelatedSocket.closed.then(() => { unrelatedClosed = true; });
			const [changed, withdrawn] = [await again.connect(), await bo.connect()];
			await api.request(ADMIN_TOKEN, "PATCH", `${CLUSTERS}/remote`, { spec: { useAssignedIdentity: true } });
			await api.request(ADMIN_TOKEN, "DELETE", `${CLUSTERS}/leaving`);
			await Promise.all([closesSoon(changed.closed, "changing the registration", REFRESH_MS), closesSoon(withdrawn.closed, "deleting the registration", REFRESH_MS)]);
			assert.equal(unrelatedClosed, false, "other sessions stay open");
			const last = await signIn("anna");
			await until("the changed cluster", async () => (await namespaces(last, "remote")).status === 200);
			assert.deepEqual((await account(last, "remote")).kubernetesGroups, ["developers", "kubecove:viewers"]);
			assert.match(await (await namespaces(last, "leaving")).text(), /failed to load current context/);
			unrelatedSocket.close();
		} finally {
			output = await server.stop();
		}
		assert.match(output, /cluster_unavailable/);
		assert.ok(![remoteAccount, narrowAccount, ADMIN_TOKEN].some((token) => output.includes(token)), "the log holds no credential");
		return "server, registered clusters: impersonation, assigned groups by registration, refused credentials, withdrawal";
	} finally {
		await remote.stop();
	}
}

/** Installs the chart's account in the other cluster and returns its token. */
async function installRemoteAccount(remote: ApiServer, namespace: string, ...values: string[]): Promise<string> {
	await remote.apply(namespaceManifest(namespace) + await renderChart(namespace, remote.version, ["remoteCluster=true", ...values]) + REMOTE_GRANTS);
	return remote.serviceAccountToken(namespace, "kubecove");
}
