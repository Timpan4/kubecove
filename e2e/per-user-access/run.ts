//! Tests per-user access against real Kubernetes API servers. Each version runs in its own
//! processes and temporary directory. No existing cluster or kubeconfig is used.
//!
//! KUBECOVE_ENVTEST_DIR holds one directory per version with etcd, kube-apiserver and kubectl,
//! as published by kubernetes-sigs/controller-tools. `--versions=1.37.0,1.38.0` picks some.
import assert from "node:assert/strict";
import { mkdtemp, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createCertificates, freePort, startApiServer } from "./api-server";
import { checkAllowlistProfile, checkDefaultProfile, checkReadOnlyProfile } from "./cluster-checks";
import { startProvider } from "./provider";
import { checkServer } from "./server-checks";

const API_AUDIENCE = "kubernetes";

async function runVersion(root: string, version: string): Promise<string[]> {
	const directory = await mkdtemp(join(tmpdir(), `kubecove-access-${version}-`));
	const stops: Array<() => Promise<void>> = [];
	try {
		const certificates = await createCertificates(directory);
		const provider = startProvider(freePort(), certificates, "kubecove");
		stops.push(() => Promise.resolve(provider.stop()));
		const api = await startApiServer(join(root, version), join(directory, "api"), certificates, { issuer: provider.issuer, audience: API_AUDIENCE });
		stops.push(api.stop);
		assert.equal(api.version, version, `Expected Kubernetes ${version}, got ${api.version}`);
		return [
			...await checkDefaultProfile(api),
			...await checkAllowlistProfile(api),
			...await checkReadOnlyProfile(api),
			...await checkServer({ api, provider, certificates, directory, assets: join(root, version), audience: API_AUDIENCE }),
		];
	} finally {
		for (const stop of stops.reverse()) await stop();
		await rm(directory, { recursive: true, force: true });
	}
}

const root = process.env.KUBECOVE_ENVTEST_DIR;
if (!root) throw new Error("Set KUBECOVE_ENVTEST_DIR. See e2e/per-user-access/README.md.");
const wanted = process.argv.find((argument) => argument.startsWith("--versions="))?.slice("--versions=".length).split(",");
const versions = wanted ?? (await readdir(root, { withFileTypes: true })).filter((entry) => entry.isDirectory() && /^1\.\d+\.\d+$/.test(entry.name)).map((entry) => entry.name).sort();
if (versions.length === 0) throw new Error(`No Kubernetes versions in ${root}`);
// Each version starts two control planes alongside the server build checks in CI.
const batchSize = 3;
let failed = false;
for (let start = 0; start < versions.length; start += batchSize) {
	const batch = versions.slice(start, start + batchSize);
	const results = await Promise.allSettled(batch.map((version) => runVersion(root, version)));
	for (const [index, result] of results.entries()) {
		console.log(`Kubernetes ${batch[index]}: ${result.status === "fulfilled" ? "passed" : "FAILED"}`);
		if (result.status === "fulfilled") {
			for (const line of result.value) console.log(`  ${line}`);
		} else {
			failed = true;
			console.log(`  ${result.reason instanceof Error ? result.reason.message : String(result.reason)}`);
		}
	}
}
process.exit(failed ? 1 : 0);
