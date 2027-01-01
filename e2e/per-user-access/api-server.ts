//! A real kube-apiserver and etcd as plain child processes, without nodes, containers or root.
//! RBAC, admission, impersonation and custom resources behave as in any cluster.
import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import type { JsonObject, JsonValue } from "../../src/lib/types";

export const ADMIN_TOKEN = "disposable-admin-token";
const READY_TIMEOUT_MS = 40_000;

export async function run(command: string[], stdin?: string): Promise<string> {
	const child = Bun.spawn(command, { stdin: stdin === undefined ? "ignore" : new Blob([stdin]), stdout: "pipe", stderr: "pipe" });
	const [stdout, stderr, status] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited]);
	if (status !== 0) throw new Error(`${command[0]} ${command[1] ?? ""} failed: ${stderr.trim() || stdout.trim()}`);
	return stdout;
}

// The OS can reissue a probe's port before the child process binds it.
// All versions share this short-lived runner, so don't reuse ports during a run.
const assignedPorts = new Set<number>();
export function freePort(): number {
	for (let attempt = 0; attempt < 32; attempt++) {
		const listener = Bun.listen({ hostname: "127.0.0.1", port: 0, socket: { data() {} } });
		const { port } = listener;
		listener.stop(true);
		if (assignedPorts.has(port)) continue;
		assignedPorts.add(port);
		return port;
	}
	throw new Error("Could not allocate a distinct loopback port");
}

export interface Certificates {
	ca: string;
	cert: string;
	key: string;
}

/** A throwaway authority and one certificate for localhost, 127.0.0.1 and `addresses`. */
export async function createCertificates(directory: string, addresses: string[] = []): Promise<Certificates> {
	const file = (name: string) => join(directory, name);
	await run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=per-user-access-test-ca",
		"-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign", "-keyout", file("ca.key"), "-out", file("ca.crt")]);
	await run(["openssl", "req", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=localhost", "-keyout", file("tls.key"), "-out", file("tls.csr")]);
	await writeFile(file("tls.ext"), `subjectAltName=${["DNS:localhost", "IP:127.0.0.1", ...addresses.map((address) => `IP:${address}`)].join()}\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\n`);
	await run(["openssl", "x509", "-req", "-days", "2", "-in", file("tls.csr"), "-CA", file("ca.crt"), "-CAkey", file("ca.key"), "-CAcreateserial", "-extfile", file("tls.ext"), "-out", file("tls.crt")]);
	return { ca: file("ca.crt"), cert: file("tls.crt"), key: file("tls.key") };
}

export interface Impersonated {
	user: string;
	groups?: string[];
	subject?: string;
}

export interface ApiResult {
	status: number;
	body: JsonValue;
	message: string;
}

export interface ApiServer {
	url: string;
	version: string;
	/** Sends one request as `token`, optionally impersonating. */
	request(token: string, method: string, path: string, body?: JsonObject, as?: Impersonated): Promise<ApiResult>;
	/** Applies manifests as the cluster administrator. */
	apply(manifests: string): Promise<void>;
	serviceAccountToken(namespace: string, name: string): Promise<string>;
	stop(): Promise<void>;
}

async function logTail(log: Bun.BunFile): Promise<string> {
	return (await log.text()).trimEnd().split("\n").slice(-8).join("\n");
}

export async function startApiServer(assets: string, directory: string, certificates: Certificates, oidc: { issuer: string; audience: string; ca?: string }): Promise<ApiServer> {
	const ca = await Bun.file(certificates.ca).text();
	await mkdir(directory, { recursive: true });
	await writeFile(join(directory, "tokens.csv"), `${ADMIN_TOKEN},admin,admin,"system:masters"\n`, { mode: 0o600 });
	await run(["openssl", "genrsa", "-out", join(directory, "sa.key"), "2048"]);
	const port = freePort();
	const log = Bun.file(join(directory, "api-server.log"));
	const etcdUrl = `http://127.0.0.1:${freePort()}`;
	const etcdLog = Bun.file(join(directory, "etcd.log"));
	const etcd = Bun.spawn([join(assets, "etcd"), "--data-dir", join(directory, "etcd"), "--unsafe-no-fsync",
		"--listen-client-urls", etcdUrl, "--advertise-client-urls", etcdUrl,
		"--listen-peer-urls", `http://127.0.0.1:${freePort()}`], { stdout: "ignore", stderr: etcdLog });
	let api: Bun.Subprocess;
	try {
		const etcdDeadline = Date.now() + READY_TIMEOUT_MS;
		for (;;) {
			const health = await fetch(`${etcdUrl}/health`, { signal: AbortSignal.timeout(1000) }).catch(() => null);
			if (health?.ok && etcd.exitCode === null) break;
			if (Date.now() > etcdDeadline || etcd.exitCode !== null) {
				throw new Error(`etcd did not become ready:\n${await logTail(etcdLog)}`);
			}
			await Bun.sleep(200);
		}
		api = Bun.spawn([join(assets, "kube-apiserver"),
			`--etcd-servers=${etcdUrl}`, "--bind-address=127.0.0.1", "--endpoint-reconciler-type=none", `--secure-port=${port}`,
			`--tls-cert-file=${certificates.cert}`, `--tls-private-key-file=${certificates.key}`, `--cert-dir=${join(directory, "certs")}`,
			"--service-cluster-ip-range=10.0.0.0/24", "--authorization-mode=RBAC", `--token-auth-file=${join(directory, "tokens.csv")}`,
			"--service-account-issuer=https://kubernetes.default.svc", `--service-account-key-file=${join(directory, "sa.key")}`, `--service-account-signing-key-file=${join(directory, "sa.key")}`,
			"--disable-admission-plugins=ServiceAccount", `--oidc-issuer-url=${oidc.issuer}`, `--oidc-client-id=${oidc.audience}`, `--oidc-ca-file=${oidc.ca ?? certificates.ca}`,
			"--oidc-username-claim=sub", "--oidc-username-prefix=oidc:", "--oidc-groups-claim=groups", "--oidc-groups-prefix=oidc:",
		], { stdout: "ignore", stderr: log });
	} catch (error) {
		etcd.kill();
		await etcd.exited;
		throw error;
	}
	const url = `https://127.0.0.1:${port}`;

	async function request(token: string, method: string, path: string, body?: JsonObject, as?: Impersonated): Promise<ApiResult> {
		const headers = new Headers({ Authorization: `Bearer ${token}` });
		if (body) headers.set("Content-Type", method === "PATCH" ? "application/merge-patch+json" : "application/json");
		if (as) {
			headers.set("Impersonate-User", as.user);
			for (const group of as.groups ?? []) headers.append("Impersonate-Group", group);
			if (as.subject) headers.set("Impersonate-Extra-kubecove.io%2fsubject", as.subject);
		}
		// Bun joins repeated headers with a comma, which Kubernetes reads as one group.
		assert.ok((as?.groups?.length ?? 0) <= 1, "impersonate one group per request here");
		const response = await fetch(`${url}${path}`, { method, headers, body: body && JSON.stringify(body), tls: { ca } });
		const text = await response.text();
		let parsed: JsonValue = text;
		try {
			parsed = JSON.parse(text);
		} catch {
			// Some endpoints answer in plain text.
		}
		return { status: response.status, body: parsed, message: text };
	}

	const stop = async () => {
		api.kill();
		await api.exited;
		etcd.kill();
		await etcd.exited;
	};
	const deadline = Date.now() + READY_TIMEOUT_MS;
	for (;;) {
		const ready = await request(ADMIN_TOKEN, "GET", "/readyz").catch(() => null);
		if (ready?.status === 200) break;
		if (Date.now() > deadline || api.exitCode !== null || etcd.exitCode !== null) {
			await stop();
			throw new Error(`kube-apiserver did not become ready:\n${await logTail(log)}\netcd:\n${await logTail(etcdLog)}`);
		}
		await Bun.sleep(200);
	}
	const info = await request(ADMIN_TOKEN, "GET", "/version").catch(async (error) => {
		await stop();
		throw error;
	});
	const version = /"gitVersion":\s*"v([^"]+)"/.exec(info.message)?.[1] ?? "unknown";
	return {
		url,
		version,
		request,
		async apply(manifests) {
			await run([join(assets, "kubectl"), `--server=${url}`, `--certificate-authority=${certificates.ca}`, `--token=${ADMIN_TOKEN}`, "--kubeconfig=/dev/null", "apply", "-f", "-"], manifests);
		},
		async serviceAccountToken(namespace, name) {
			const result = await request(ADMIN_TOKEN, "POST", `/api/v1/namespaces/${namespace}/serviceaccounts/${name}/token`, { apiVersion: "authentication.k8s.io/v1", kind: "TokenRequest", spec: {} });
			const token = /"token":\s*"([^"]+)"/.exec(result.message)?.[1];
			assert.ok(token, `no token for ${name}: ${result.status}`);
			return token;
		},
		stop,
	};
}
