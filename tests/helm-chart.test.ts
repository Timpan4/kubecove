import { describe, expect, test } from "bun:test";
import { run } from "../e2e/per-user-access/api-server";
import { CHART, chartValues, renderChart, serverArguments } from "../e2e/per-user-access/chart";

const ISSUER = "https://id.example.com/";
const render = (values: string[] = [], version = "1.36.0") => renderChart("kubecove", version, chartValues(ISSUER, ...values));

// GitHub's runners have helm. A workstation without it skips these.
describe.skipIf(!Bun.which("helm") && !process.env.CI)("KubeCove Helm chart", () => {
	test("impersonates by default and gives its own account no workload permission", async () => {
		const manifests = await render();
		const args = serverArguments(manifests);
		expect(args).toContain("--kubernetes-impersonation");
		expect(args[args.indexOf("--users-namespace") + 1]).toBe("kubecove");
		expect(args).not.toContain("--read-only");
		expect(manifests).not.toContain("name: view");
	});

	test("creates users only when autoCreateUsers is on", async () => {
		expect(await render()).toContain("verbs: [get, list, watch, create]");
		const off = await render(["autoCreateUsers=false"]);
		expect(off).toContain("verbs: [get, list, watch]");
		expect(off).not.toContain("user-auto-create");
		expect(off).toContain("user-escalation");
	});

	test("never renders a rule that an empty name list would widen", async () => {
		const manifests = await render(["impersonation.allowedUsers={alex}"]);
		expect(manifests).toContain("- kubecove:user\n      - alex");
		expect(manifests).not.toContain("resources: [groups]");
		expect(manifests).not.toContain("resources: [users, groups]");
	});

	test("read-only mode holds no plain impersonate verb, and no Secrets or exec", async () => {
		const manifests = await render(["capabilities.readOnly=true"]);
		const role = manifests.slice(manifests.indexOf("kind: ClusterRole\n"), manifests.indexOf("kind: ClusterRoleBinding"));
		expect(role).toContain("impersonate:user-info");
		expect(role).not.toMatch(/verbs: \["?(impersonate|\*)"?\]/);
		expect(role).not.toMatch(/- secrets|pods\/exec|proxy/);
		expect(role).not.toContain('apiGroups: ["*"]');
	});

	test("forwarded tokens need no impersonation permission", async () => {
		const manifests = await render(["kubernetesAccess.mode=forwardToken", "kubernetesAccess.audience=kubernetes"]);
		expect(serverArguments(manifests)).toContain("--oidc-kubernetes-credentials");
		expect(manifests).not.toContain("impersonator");
	});

	test("shared mode works without OIDC and installs no users", async () => {
		const child = Bun.spawn(["helm", "template", "kubecove", CHART, "--set", "image.tag=test", "--set", "kubernetesAccess.mode=shared"], { stdout: "pipe", stderr: "pipe" });
		const manifests = await new Response(child.stdout).text();
		expect(await child.exited).toBe(0);
		expect(serverArguments(manifests)).toEqual(["--quiet", "--data-dir", "/data/kubecove", "--listen", "127.0.0.1:8080", "--public-origin", "http://localhost:8080"]);
		expect(manifests).not.toContain("CustomResourceDefinition");
	});

	test("reads only the listed credential Secrets, and no clusters without one", async () => {
		const without = await render();
		expect(serverArguments(without)).not.toContain("--registered-clusters");
		expect(without).not.toContain("resources: [secrets]");
		const manifests = await render(["registeredClusters.credentialSecrets={prod,staging}"]);
		expect(serverArguments(manifests)).toContain("--registered-clusters");
		expect(manifests).toContain("resources: [secrets]\n    resourceNames:\n      - prod\n      - staging\n    verbs: [get]");
	});

	test("a remote cluster gets the same capped account and nothing else", async () => {
		const kinds = (manifests: string) => [...manifests.matchAll(/^kind: (\w+)$/gm)].map(([, kind]) => kind).sort();
		const install = async (...values: string[]) => run(["helm", "template", "kubecove", CHART, "--namespace", "kubecove", "--kube-version", "1.36.0", ...["remoteCluster=true", ...values].flatMap((value) => ["--set", value])]);
		expect(kinds(await install())).toEqual(["ClusterRole", "ClusterRoleBinding", "Secret", "ServiceAccount"]);
		const rules = (manifests: string) => /kind: ClusterRole\n[\s\S]*?rules:([\s\S]*?)\n---/.exec(manifests)?.[1];
		const capped = ["capabilities.readOnly=true", "impersonation.allowedGroups={dev}"];
		expect(rules(await install(...capped))).toBe(rules(await render(capped)));
		await expect(install("registeredClusters.credentialSecrets={prod}")).rejects.toThrow(/no effect with remoteCluster/);
		await expect(install("kubernetesAccess.mode=shared")).rejects.toThrow(/requires kubernetesAccess.mode=impersonation/);
	});

	const forward = ["kubernetesAccess.mode=forwardToken", "kubernetesAccess.audience=kubernetes"];
	const refused: Array<[string, string[], RegExp]> = [
		["read-only with forwarded tokens", [...forward, "capabilities.readOnly=true"], /capabilities.readOnly has no effect/],
		["a default group with forwarded tokens", [...forward, "users.defaultGroup=x"], /users.defaultGroup has no effect/],
		["an allowlist with forwarded tokens", [...forward, "impersonation.allowedGroups={x}"], /allowedGroups has no effect/],
		["forwarded tokens without an audience", ["kubernetesAccess.mode=forwardToken"], /requires kubernetesAccess.audience/],
		["an exception without read-only", ["capabilities.exec=true"], /which is off/],
		["a wildcard API group", ["capabilities.readOnly=true", "capabilities.extraReadApiGroups={*}"], /wildcard/],
		["an empty API group", ["capabilities.readOnly=true", "capabilities.extraReadApiGroups[0]="], /empty name/],
		["writes in KubeCove's namespace", ["capabilities.readOnly=true", "capabilities.writes.namespaces={kubecove}"], /own namespace/],
		["an empty allowed group", ["impersonation.allowedGroups[0]="], /exact names/],
		["a wildcard allowed user", ["impersonation.allowedUsers={*}"], /exact names/],
		["a system group", ["impersonation.allowedGroups={System:masters}"], /system: names/],
		["a reserved username", ["impersonation.allowedUsers={kubecove:admin}"], /cannot include kubecove:/],
		["a system default group", ["users.defaultGroup=system:masters"], /cannot be a system: group/],
		["a default group outside the allowlist", ["users.defaultGroup=a", "impersonation.allowedGroups={b}"], /must also be in/],
		["a reserved prefix", ["oidc.groupsPrefix=kubecove:"], /groupsPrefix cannot start/],
		["registered clusters with forwarded tokens", [...forward, "registeredClusters.credentialSecrets={prod}"], /credentialSecrets has no effect/],
		["a wildcard credential Secret", ["registeredClusters.credentialSecrets={*}"], /exact Secret names/],
		["an empty credential Secret", ["registeredClusters.credentialSecrets[0]="], /exact Secret names/],
		["its own TLS Secret as a credential", ["registeredClusters.credentialSecrets={tls}"], /own TLS or OIDC Secret/],
		["plain HTTP", ["publicOrigin=http://localhost"], /https:\/\//],
	];
	for (const [name, values, reason] of refused) {
		test(`refuses ${name}`, async () => {
			await expect(render(values)).rejects.toThrow(reason);
		});
	}

	test("refuses read-only mode where Kubernetes cannot enforce it", async () => {
		await expect(render(["capabilities.readOnly=true"], "1.35.4")).rejects.toThrow(/constrained impersonation/);
	});
});
