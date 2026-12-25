//! Installs the Helm chart in a throwaway Kind cluster and opens logs, terminals and forwards as
//! different people, on both per-user routes and under the read-only cap. See README.md.
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { MyAccount } from "../../src/lib/account-types";
import { channelMarker } from "../harness/server-session";
import { type Certificates, createCertificates, freePort, run } from "./api-server";
import { CHART } from "./chart";
import { closesSoon, serverClient, type Channel, type Server, type Session } from "./client";
import { type Person, startProvider } from "./provider";

const CLUSTER = `kubecove-access-${randomUUID().slice(0, 8)}`;
const SERVER_REPOSITORY = "localhost/kubecove-access-server";
const NAMESPACE = "kubecove";
const CONTEXT = "in-cluster";
const POD = "target";
const TARGET = { clusterContext: CONTEXT, namespace: "workloads", podName: POD, container: "web" };
const WORKLOAD_IMAGE = "docker.io/library/busybox:1.38.0@sha256:fd7dc98638c8e305f4dc34e979f1c0fdfdcaeb0fbf8fcff77ae834b6da3d7e6e";
const LOCAL_WORKLOAD = "localhost/kubecove-access-workload:test";
const FRAME_MS = 15_000;
/** Kubernetes RBAC's refusal, or KubeCove's own under the read-only cap. */
const REFUSED = /forbidden|read-only mode/i;

function required(name: string): string {
	const value = process.env[name];
	if (!value) throw new Error(`Set ${name}. See e2e/per-user-access/README.md.`);
	return value;
}

const engine = process.env.KIND_EXPERIMENTAL_PROVIDER ?? "docker";
const kind = process.env.KUBECOVE_KIND_BINARY ?? "kind";

/** Built-in roles, which the controller manager fills in on a real cluster. */
const WORKLOADS = `---
apiVersion: v1
kind: Namespace
metadata: { name: workloads }
---
apiVersion: v1
kind: Pod
metadata: { name: ${POD}, namespace: workloads }
spec:
  terminationGracePeriodSeconds: 0
  containers:
    - name: web
      image: ${LOCAL_WORKLOAD}
      imagePullPolicy: Never
      command: [sh, -c, "echo kubecove-log-marker; mkdir /www; echo kubecove-http-marker > /www/index.html; exec httpd -f -p 8080 -h /www"]
${[["edit", "developers"], ["view", "viewers"]].map(([role, group]) => `---
apiVersion: rbac.authorization.k8s.io/v1
kind: RoleBinding
metadata: { name: ${group}, namespace: workloads }
roleRef: { apiGroup: rbac.authorization.k8s.io, kind: ClusterRole, name: ${role} }
subjects:
  - { kind: Group, apiGroup: rbac.authorization.k8s.io, name: ${group} }
  - { kind: Group, apiGroup: rbac.authorization.k8s.io, name: "oidc:${group}" }
`).join("")}---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRoleBinding
metadata: { name: test-admins }
roleRef: { apiGroup: rbac.authorization.k8s.io, kind: ClusterRole, name: cluster-admin }
subjects: [{ kind: Group, apiGroup: rbac.authorization.k8s.io, name: test-admins }]
`;

/** kind applies only the patch whose version matches the one it generates. */
function kindConfig(issuer: string, ca: string): string {
	const args = { "oidc-issuer-url": issuer, "oidc-client-id": "kubernetes", "oidc-ca-file": "/etc/kubernetes/pki/test-oidc-ca.crt", "oidc-username-claim": "sub", "oidc-username-prefix": "oidc:", "oidc-groups-claim": "groups", "oidc-groups-prefix": "oidc:" };
	const patches = [
		{ apiVersion: "kubeadm.k8s.io/v1beta3", kind: "ClusterConfiguration", apiServer: { extraArgs: args } },
		{ apiVersion: "kubeadm.k8s.io/v1beta4", kind: "ClusterConfiguration", apiServer: { extraArgs: Object.entries(args).map(([name, value]) => ({ name, value })) } },
	];
	return JSON.stringify({
		kind: "Cluster", apiVersion: "kind.x-k8s.io/v1alpha4",
		nodes: [{ role: "control-plane", extraMounts: [{ hostPath: ca, containerPath: args["oidc-ca-file"], readOnly: true }], kubeadmConfigPatches: patches.map((patch) => JSON.stringify(patch)) }],
	});
}

async function until<Found>(what: string, find: () => Found | undefined | false | Promise<Found | undefined | false>, detail = () => "", limit = FRAME_MS): Promise<Found> {
	const deadline = Date.now() + limit;
	while (Date.now() < deadline) {
		const found = await find();
		if (found) return found;
		await Bun.sleep(50);
	}
	throw new Error(`timed out waiting for ${what}: ${detail()}`);
}

let nextChannel = 0;

async function person(server: Server, who: Person) {
	const session = await server.open(await server.signIn(who));
	return { session, channel: await session.connect(), account: await session.call<MyAccount>("get_my_account") };
}

/** Text the server sent on one command channel, with the JSON escapes that split terminal output. */
const sent = (channel: Channel, id: number) => channel.frames.filter((frame) => frame.includes(`"channelId":${id},`) || frame.includes(`"channelId":${id}}`)).join("\n");

async function readLogs({ session, channel }: { session: Session; channel: Channel }) {
	const id = ++nextChannel;
	await session.call("start_pod_log_stream", { request: { ...TARGET, tailLines: 20 }, channel: channelMarker(id) });
	await until("the Pod's log", () => sent(channel, id).includes("kubecove-log-marker"), () => sent(channel, id));
}

async function openTerminal({ session, channel }: { session: Session; channel: Channel }) {
	const id = ++nextChannel;
	const command = ["sh", "-i"];
	const response = await session.raw("start_pod_exec_session", {
		request: { ...TARGET, command, stdin: true, tty: true, terminalSize: { cols: 80, rows: 24 }, confirmation: { acknowledged: true, target: `${CONTEXT}/workloads/Pod/${POD}/container/web`, command: JSON.stringify(command) } },
		channel: channelMarker(id),
	});
	return { response, output: () => sent(channel, id) };
}

async function useTerminal(who: { session: Session; channel: Channel }) {
	const { response, output } = await openTerminal(who);
	assert.equal(response.status, 200, await response.clone().text());
	const { id }: { id: string } = await response.json();
	await until("a running terminal", () => output().includes('"running"'), output);
	// The shell computes the answer, so an echo of the typed line cannot pass.
	await who.session.call("write_pod_exec_stdin", { sessionId: id, data: "echo answer-$((6*7))\n" });
	await until("terminal output", () => output().includes("answer-42"), output);
	return id;
}

async function refusedTerminal(who: { session: Session; channel: Channel }) {
	const { response, output } = await openTerminal(who);
	const early = response.status === 200 ? "" : await response.text();
	await until("a refused terminal", () => REFUSED.test(early + output()), () => early + output());
	assert.ok(!output().includes('"running"'), "a refused terminal never runs");
}

/** Registers a forward and opens one connection. Returns the server's last answer. */
async function openForward(channel: Channel) {
	const [forwardId, connectionId] = [randomUUID(), randomUUID()];
	const answer = (key: string) => until("a tunnel answer", () => channel.frames.find((frame) => frame.includes(key) && frame.includes('"tunnel_')), () => channel.frames.slice(-3).join());
	channel.send(JSON.stringify({ type: "tunnel_register", forwardId, request: { clusterContext: CONTEXT, namespace: "workloads", podName: POD, remotePort: 8080 } }));
	const registered = await answer(forwardId);
	if (!registered.includes('"tunnel_registered"')) return { connectionId, answer: registered };
	channel.send(JSON.stringify({ type: "tunnel_open", forwardId, connectionId }));
	return { connectionId, answer: await answer(connectionId) };
}

async function useForward({ channel }: { channel: Channel }) {
	const { connectionId, answer } = await openForward(channel);
	assert.match(answer, /"tunnel_opened"/);
	const header = Buffer.concat([Buffer.from([0, connectionId.length]), Buffer.from(connectionId)]);
	channel.send(Buffer.concat([header, Buffer.from("GET / HTTP/1.0\r\n\r\n")]));
	const received = () => Buffer.concat(channel.binary.map((frame) => frame.subarray(header.length))).toString();
	await until("the forwarded page", () => received().includes("kubecove-http-marker"), () => `${received()} ${channel.frames.slice(-3).join()}`);
}

async function refusedForward({ channel }: { channel: Channel }) {
	const { connectionId, answer } = await openForward(channel);
	if (REFUSED.test(answer)) return;
	await until("a refused forward", () => channel.frames.some((frame) => frame.includes(connectionId) && REFUSED.test(frame)), () => channel.frames.slice(-3).join());
	assert.equal(channel.binary.length, 0, "a refused forward carries no bytes");
}

async function main() {
	const [serverImage, nodeImage] = [required("KUBECOVE_SERVER_IMAGE"), required("KUBECOVE_KIND_NODE_IMAGE")];
	const directory = await mkdtemp(join(tmpdir(), "kubecove-access-kind-"));
	const kubeconfig = join(directory, "kubeconfig");
	const kubectl = (args: string[], stdin?: string) => run(["kubectl", "--kubeconfig", kubeconfig, ...args], stdin);
	const stops: Array<() => Promise<void>> = [() => rm(directory, { recursive: true, force: true })];

	/** Upgrades the release to `values`, then reaches its Service like a browser would. */
	async function install(name: string, certificates: Certificates, issuer: string, provider: ReturnType<typeof startProvider>, values: string[], check: (server: Server) => Promise<void>) {
		const port = freePort();
		const origin = `https://localhost:${port}`;
		const settings = [`image.repository=${SERVER_REPOSITORY}`, `image.tag=${CLUSTER}`, "image.pullPolicy=Never", "tls.secretName=tls", `publicOrigin=${origin}`, `oidc.issuer=${issuer}`, "oidc.clientId=kubecove", ...values];
		await run(["helm", "--kubeconfig", kubeconfig, "upgrade", "--install", "kubecove", CHART, "--namespace", NAMESPACE, "--wait", "--timeout", "2m", ...settings.flatMap((value) => ["--set", value])])
			.catch(async (error: Error) => {
				throw new Error(`${error.message}\n${await kubectl(["-n", NAMESPACE, "logs", "deployment/kubecove", "--tail=20"]).catch(String)}\n${await kubectl(["-n", NAMESPACE, "describe", "pods"]).catch(String)}`);
			});
		// kubectl's forward exits when a connection is reset, which revocation does.
		let forward: Bun.Subprocess | undefined;
		let done = false;
		const forwarding = (async () => {
			while (!done) {
				forward = Bun.spawn(["kubectl", "--kubeconfig", kubeconfig, "-n", NAMESPACE, "port-forward", "service/kubecove", `${port}:443`], { stdout: "ignore", stderr: "ignore" });
				await forward.exited;
				await Bun.sleep(100);
			}
		})();
		try {
			const server = serverClient(origin, provider, { ca: await Bun.file(certificates.ca).text() });
			await until(`the ${name} server`, server.answers);
			await check(server);
			assert.match(await kubectl(["-n", NAMESPACE, "get", "pods", "-o", "jsonpath={.items[*].status.containerStatuses[*].restartCount}"]), /^0$/, "the server never restarted");
			console.log(`ok: ${name}`);
		} catch (error) {
			console.error(await kubectl(["-n", NAMESPACE, "logs", "deployment/kubecove", "--tail=20"]).catch(String));
			throw error;
		} finally {
			done = true;
			forward?.kill();
			await forwarding;
		}
	}

	const inPod = (...command: string[]) => kubectl(["-n", "workloads", "exec", POD, "--", ...command]);

	/** What each person's own RBAC allows, then what blocking them ends. */
	async function checkPeople(server: Server, route: MyAccount["route"], audience?: string) {
		const developer = await person(server, { sub: "dev", groups: ["developers"], audience });
		const viewer = await person(server, { sub: "viewer", groups: ["viewers"], audience });
		assert.equal(developer.account.route, route);
		assert.equal(viewer.account.route, route);
		await developer.session.call("save_my_workspace", { update: { id: "w1", base: null, document: { id: "w1", name: "On call" } } });
		const [terminal] = await Promise.all([useTerminal(developer), readLogs(developer), readLogs(viewer), useForward(developer), refusedTerminal(viewer), refusedForward(viewer)]);
		const type = (path: string) => developer.session.raw("write_pod_exec_stdin", { sessionId: terminal, data: `touch ${path}\n` });
		const typed = async (path: string) => (await inPod("ls", "/tmp")).includes(path.slice("/tmp/".length));
		const [before, after] = [`/tmp/before-${route}`, `/tmp/after-${route}`];
		assert.equal((await type(before)).status, 200);
		await until("typed input to run", () => typed(before));

		await kubectl(["-n", NAMESPACE, "patch", "users.kubecove.io", developer.account.user?.userName ?? "", "--type=merge", "-p", '{"spec":{"blocked":true}}']);
		await closesSoon(developer.channel.closed, "blocking a person with a terminal and a forward");
		await until("the server after a reset connection", server.answers);
		// Kubernetes cannot end a process that an exec started, so the shell may outlive its terminal.
		assert.ok((await type(after)).status >= 400, "a blocked person's terminal takes no input");
		assert.equal(await typed(after), false);
		// The reset also dropped the viewer's socket, so their own session resumes on a new one.
		const resumed = await viewer.session.connect();
		await readLogs({ session: viewer.session, channel: resumed });
		resumed.close();
	}

	try {
		await run([engine, "pull", nodeImage]);
		await run([engine, "pull", WORKLOAD_IMAGE]);
		await run([engine, "network", "inspect", "kind"]).catch(() => run([engine, "network", "create", "kind"]));
		// The provider listens on the kind network's gateway, which Pods, the API server and this process all reach.
		const gateway = /"gateway":\s*"(\d+\.\d+\.\d+\.\d+)"/i.exec(await run([engine, "network", "inspect", "kind"]))?.[1];
		assert.ok(gateway, "the kind network has an IPv4 gateway");
		const certificates = await createCertificates(directory, [gateway]);
		const providerPort = Number(process.env.KUBECOVE_KIND_PROVIDER_PORT ?? freePort());
		const issuer = `https://${gateway}:${providerPort}/`;

		// Trust the test authority in a derived image, so the chart runs unchanged.
		await writeFile(join(directory, "Containerfile"), `FROM ${serverImage}\nCOPY --chmod=0444 ca.crt /etc/test-ca.crt\nENV SSL_CERT_FILE=/etc/test-ca.crt\n`);
		const serverTag = `${SERVER_REPOSITORY}:${CLUSTER}`;
		stops.push(async () => void await run([engine, "rmi", serverTag]));
		await run([engine, "build", "--pull=false", "-t", serverTag, "-f", join(directory, "Containerfile"), directory]);
		await run([engine, "tag", WORKLOAD_IMAGE, LOCAL_WORKLOAD]);

		stops.push(async () => void await run([kind, "delete", "cluster", "--name", CLUSTER, "--kubeconfig", kubeconfig]));
		await run([kind, "create", "cluster", "--name", CLUSTER, "--image", nodeImage, "--kubeconfig", kubeconfig, "--wait", "120s", "--config", "-"], kindConfig(issuer, certificates.ca));
		// `kind load docker-image` does not find local images with Podman.
		await Promise.all([serverTag, LOCAL_WORKLOAD].map(async (image, index) => {
			const archive = join(directory, `image-${index}.tar`);
			await run([engine, "save", "-o", archive, image]);
			await run([kind, "load", "image-archive", "--name", CLUSTER, archive]);
		}));
		// The network's bridge exists only while a container uses it.
		const provider = startProvider(providerPort, certificates, "kubecove", { host: gateway, listen: gateway });
		stops.push(() => Promise.resolve(void provider.stop()));

		await kubectl(["apply", "-f", "-"], WORKLOADS);
		await kubectl(["create", "namespace", NAMESPACE]);
		await kubectl(["-n", NAMESPACE, "create", "secret", "tls", "tls", `--cert=${certificates.cert}`, `--key=${certificates.key}`]);
		await kubectl(["-n", "workloads", "wait", "--for=condition=Ready", `pod/${POD}`, "--timeout=60s"]);
		const version = /"gitVersion":\s*"v([^"]+)"/.exec(await kubectl(["get", "--raw", "/version"]))?.[1] ?? "";
		console.log(`Kubernetes ${version}`);

		await install("impersonation: logs, terminals and forwards follow each person's RBAC, and blocking ends them", certificates, issuer, provider, [], (server) => checkPeople(server, "impersonation"));
		const workspaces = () => kubectl(["-n", NAMESPACE, "get", "workspaces.kubecove.io", "-o", "name"]);
		assert.notEqual((await workspaces()).trim(), "", "the developer saved a workspace");
		await kubectl(["-n", NAMESPACE, "delete", "users.kubecove.io", "--all"]);
		// The garbage collector looks for new resource types every 30 seconds.
		await until("Kubernetes to delete the workspaces with their owner", async () => (await workspaces()).trim() === "", undefined, 120_000);
		console.log("ok: deleting a user deletes their workspaces");
		await install("forwarded tokens: the same, with Kubernetes naming the person", certificates, issuer, provider, ["kubernetesAccess.mode=forwardToken", "kubernetesAccess.audience=kubernetes"], (server) => checkPeople(server, "forwardedToken", "kubernetes"));
		if (Bun.semver.order(version, "1.36.0") >= 0) {
			await install("read-only: a cluster admin reads logs but opens no terminal or forward", certificates, issuer, provider, ["capabilities.readOnly=true"], async (server) => {
				const admin = await person(server, { sub: "admin", groups: ["test-admins"] });
				await Promise.all([readLogs(admin), refusedTerminal(admin), refusedForward(admin)]);
			});
			await install("read-only with exec allowed: a cluster admin opens a terminal", certificates, issuer, provider, ["capabilities.readOnly=true", "capabilities.exec=true"], async (server) => {
				await useTerminal(await person(server, { sub: "admin", groups: ["test-admins"] }));
			});
		}
	} finally {
		for (const stop of stops.reverse()) await stop().catch((error: Error) => console.error(`cleanup: ${error.message}`));
	}
}

await main();
