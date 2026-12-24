import { describe, expect, test } from "bun:test";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { parseAllDocuments, parseDocument } from "yaml";
import type { RecoveryReport } from "../../src/lib/recovery-types";
import { type DropPoint, startDroppingProxy } from "./dropping-proxy";
import { fluxControllers, fluxManifest, fluxPin, validateFluxPin } from "./flux";
import { commitScript } from "./git-edit";
import { httpdPins, validateHttpdPins, withGitHttp } from "./git-http";
import { assertOwnedObject, deleteArgs, type LabObject, markOwned, ownerLabel, ownerValue } from "./lab-owner";
import { fixturePaths } from "./platform";
import { argoObjects, chartFiles, configFiles, deliveryFiles, fluxObjects, helmReleaseObject, namespaceObject, operatorObjects } from "./recovery-fixtures";
import { argoApplicationNamespace, withArgoNamespace } from "./recovery-lab";
import { claimsSuccess, finishedArgoOperations, fluxReconciliations, isStaleReview, newPodsReady, staysFinal, submitReviewed } from "./recovery-proof";

const owner = "kubecove-e2e-run-1";
const documents = (source: string): LabObject[] => parseAllDocuments(source).map((document) => document.toJS());
const field = (object: LabObject | undefined, path: string[]) => parseDocument(JSON.stringify(object ?? {})).getIn(path);
const names = { name: "app", namespace: "e2e-app", branch: "lab-app", path: "app" };
const delivery = { name: "app", namespace: "e2e-app", owner, marker: "one" };

function fluxSource() {
	const labels = (component: string) => ({ "app.kubernetes.io/component": component, "app.kubernetes.io/part-of": "flux" });
	const controllers = [...Object.entries(fluxPin.controllers).map(([name, { image, version }]) => ({ name, image: `${image}:${version}` })), { name: "notification-controller", image: "ghcr.io/fluxcd/notification-controller:v1.0.0" }];
	const objects = [
		{ apiVersion: "v1", kind: "Namespace", metadata: { name: "flux-system" } },
		{ apiVersion: "networking.k8s.io/v1", kind: "NetworkPolicy", metadata: { name: "allow-webhooks" }, spec: {} },
		{ apiVersion: "rbac.authorization.k8s.io/v1", kind: "ClusterRoleBinding", metadata: { name: "crd-controller" }, subjects: controllers.map(({ name }) => ({ kind: "ServiceAccount", name })) },
		...controllers.map(({ name, image }) => ({ apiVersion: "apps/v1", kind: "Deployment", metadata: { name, labels: labels(name) }, spec: { template: { spec: { containers: [{ image, args: ["--events-addr=http://notification-controller"] }] } } } })),
	];
	return objects.map((object) => JSON.stringify(object)).join("\n---\n");
}

describe("recovery lab pins", () => {
	test("accept only exact versions and digests", () => {
		expect(() => validateFluxPin()).not.toThrow();
		expect(() => validateHttpdPins()).not.toThrow();
		expect(() => validateFluxPin({ ...fluxPin, manifest: "https://github.com/fluxcd/flux2/releases/latest/download/install.yaml" })).toThrow("immutable");
		expect(() => validateFluxPin({ ...fluxPin, controllers: { "source-controller": { version: "v1.10.3", digest: "latest" } } })).toThrow("immutable");
		expect(() => validateHttpdPins({ amd64: { ...httpdPins.amd64, sha256: "" } })).toThrow("immutable");
	});
	test("install only the three wanted controllers, by digest and marked", () => {
		const objects = documents(fluxManifest(fluxSource(), owner));
		expect(objects.filter(({ kind }) => kind === "Deployment").map(({ metadata }) => metadata.name).sort()).toEqual([...fluxControllers].sort());
		for (const object of objects) expect(object.metadata.labels?.[ownerLabel]).toBe(owner);
		const text = JSON.stringify(objects);
		expect(text).not.toContain("notification-controller");
		expect(text).not.toContain("allow-webhooks");
		for (const { digest } of Object.values(fluxPin.controllers)) expect(text).toContain(digest);
	});
	test("refuse a manifest whose images do not match the pin", () => {
		expect(() => fluxManifest(fluxSource().replace(":v1.7.3", ":v1.7.4"), owner)).toThrow("shape changed for helm-controller");
	});
});

describe("recovery lab setup", () => {
	test("adds a fetch-only HTTP way in for Flux and keeps the Argo CD one", () => {
		const source = readFileSync(fixturePaths.gitServer, "utf8");
		const objects = documents(withGitHttp(source, owner));
		const spec = (kind: string) => objects.find((object) => object.kind === kind)?.spec;
		expect(spec("Service")).toMatchObject({ ports: [{ port: 9418 }, { port: 80 }] });
		expect(spec("NetworkPolicy")?.ingress).toHaveLength(2);
		expect(objects).toHaveLength(documents(source).length);
		for (const object of objects) expect(object.metadata.labels?.[ownerLabel]).toBe(owner);
	});
	test("enables the same second Argo CD namespace in both places that configure Argo CD", () => {
		const bootstrap = documents(withArgoNamespace(readFileSync(fixturePaths.argoCdValues, "utf8")))[0];
		const seeded = documents(withArgoNamespace(readFileSync(join(fixturePaths.gitops, "bootstrap/platform-applications.yaml"), "utf8"))).find(({ metadata }) => metadata.name === "platform-argocd");
		const inline = documents(String(field(seeded, ["spec", "source", "helm", "values"])))[0];
		for (const values of [bootstrap, inline]) expect(values?.configs).toHaveProperty("params", { "server.insecure": true, "application.namespaces": argoApplicationNamespace });
		expect(() => withArgoNamespace("configs: {}")).toThrow("shape changed");
	});
});

describe("ownership", () => {
	test("marks every object a spec creates or commits", () => {
		const flux = { ...names, release: "app" };
		const created = [...argoObjects(names), ...fluxObjects(names), helmReleaseObject(flux), ...operatorObjects({ name: "op", group: "", resources: ["nodes"], verbs: ["get"] })].map((object) => markOwned(object, owner));
		const committed = [...Object.values(deliveryFiles("app", { ...delivery, mode: "hold" })), ...Object.values(configFiles("extra", delivery)), chartFiles("chart", { ...delivery, mode: "ready" })["chart/templates/workload.yaml"]].flatMap((file) => documents(file ?? ""));
		expect(committed).toHaveLength(5);
		for (const object of [...created, ...committed]) expect(object.metadata.labels?.[ownerLabel]).toBe(owner);
	});
	test("refuses objects of another run and clusters the runner did not name", () => {
		const object = markOwned(namespaceObject("e2e-lab"), owner);
		expect(() => assertOwnedObject(object, owner)).not.toThrow();
		expect(() => assertOwnedObject(object, "kubecove-e2e-run-2")).toThrow("ownership marker");
		expect(() => assertOwnedObject({ kind: "Node", metadata: { name: "node" } }, owner)).toThrow("ownership marker");
		for (const cluster of ["", "production", "kind-kubecove"]) expect(() => ownerValue(cluster)).toThrow("exact runner cluster");
		expect(() => deleteArgs({ kind: "configmap", name: "" })).toThrow("exact object cleanup");
	});
	test("limits namesake Applications to their own project and namespace", () => {
		const [project, application] = argoObjects({ ...names, applicationNamespace: argoApplicationNamespace, project: "other", syncOptions: ["ServerSideApply=true"], morePaths: ["extra"] });
		expect(project).toMatchObject({ metadata: { name: "other", namespace: "argocd" }, spec: { sourceNamespaces: [argoApplicationNamespace], destinations: [{ namespace: "e2e-app" }] } });
		expect(application).toMatchObject({ metadata: { name: "app", namespace: argoApplicationNamespace }, spec: { project: "other", sources: [{ path: "app" }, { path: "extra" }], syncPolicy: { syncOptions: ["ServerSideApply=true"] } } });
	});
});

describe("disposable Git commits", () => {
	test.skipIf(process.platform === "win32")("go to a lab branch and never move main", async () => {
		const root = await mkdtemp(join(tmpdir(), "kubecove-lab-git-"));
		try {
			const repository = join(root, "fixtures.git");
			const git = (...args: string[]) => execFileSync("git", ["-C", repository, ...args], { encoding: "utf8" }).trim();
			const run = (files: Record<string, string | null>) => execFileSync("sh", ["-s"], { input: commitScript({ branch: "lab-one", message: "it's one", files }, repository, join(root, "work")), encoding: "utf8" }).trim();
			execFileSync("git", ["init", "--quiet", "--bare", "--initial-branch=main", repository]);
			const main = git("-c", "user.name=Lab test", "-c", "user.email=lab@example.invalid", "commit-tree", "-m", "seed", git("hash-object", "-t", "tree", "-w", "--stdin"));
			git("update-ref", "refs/heads/main", main);
			const first = run({ "app/a.yaml": "quote: 'é'\n", "app/b.yaml": "b" });
			const second = run({ "app/a.yaml": "two", "app/b.yaml": null });
			expect(git("rev-parse", "lab-one")).toBe(second);
			expect(git("rev-parse", "lab-one~1")).toBe(first);
			expect(git("show", `${first}:app/a.yaml`)).toBe("quote: 'é'");
			expect(git("ls-tree", "-r", "--name-only", second)).toBe("app/a.yaml");
			expect(git("rev-parse", "main")).toBe(main);
		} finally { await rm(root, { recursive: true, force: true }); }
	});
	test("refuses other branches and paths outside the repository", () => {
		expect(() => commitScript({ branch: "main", message: "", files: {} })).toThrow("lab- branch");
		for (const path of ["../x", "/etc/x", "a/../b", ".git/config", "a'b"]) expect(() => commitScript({ branch: "lab-one", message: "", files: { [path]: "" } })).toThrow("unsafe repository path");
	});
});

describe("lost answers", () => {
	const lose = async (drop: DropPoint) => {
		const received: string[] = [];
		const upstream = createServer((request, response) => { request.resume().on("end", () => { received.push(request.url ?? ""); response.end("{}"); }); });
		await new Promise<void>((resolve) => upstream.listen(0, "127.0.0.1", resolve));
		const address = upstream.address();
		if (!(address instanceof Object)) throw new Error("no port");
		const proxy = await startDroppingProxy(`http://127.0.0.1:${address.port}`, "write", drop);
		const post = (command: string) => fetch(`${proxy.origin}/api/v1/invoke/${command}`, { method: "POST", body: "{}" }).then((response) => response.status, () => "lost");
		try { return { read: await post("read"), write: await post("write"), received, seen: proxy.seen }; } finally { await proxy.close(); upstream.closeAllConnections(); upstream.close(); }
	};
	test("hide an answer the server gave, once", async () => {
		expect(await lose("afterResponse")).toEqual({ read: 200, write: "lost", received: ["/api/v1/invoke/read", "/api/v1/invoke/write"], seen: { sent: 1, answered: [200] } });
	});
	test("break before the answer without sending twice", async () => {
		const { read, write, received, seen } = await lose("afterSend");
		expect([read, write, seen.sent]).toEqual([200, "lost", 1]);
		expect(received.filter((url) => url.endsWith("/write")).length).toBeLessThanOrEqual(1);
	});
});

describe("proof", () => {
	test("retries only a refusal that comes before the write", async () => {
		for (const message of ["Application changed since operation review", "Nothing was written. Kustomization a/b changed since the review. Review the operation again.", "resource changed since the action was reviewed"]) expect(isStaleReview(message)).toBe(true);
		let reviews = 0;
		const review = async () => { reviews += 1; return reviews; };
		expect(await submitReviewed(review, async (value) => { if (value < 3) throw new Error("Application changed since operation review"); return value; })).toEqual({ reviewed: 3, result: 3 });
		reviews = 0;
		for (const message of ["fetch failed", "another Argo CD operation replaced the one you reviewed", "Kubernetes denied patch nodes"]) await expect(submitReviewed(review, async () => { throw new Error(message); })).rejects.toThrow(message);
		expect(reviews).toBe(3);
	});
	test("accepts a rollout only with new, ready Pods of the current generation", () => {
		const deployment = { metadata: { generation: 2 }, spec: { replicas: 1 }, status: { observedGeneration: 2, replicas: 1, updatedReplicas: 1, readyReplicas: 1 } };
		const pod = (uid: string, status = "True") => ({ metadata: { uid }, status: { conditions: [{ type: "Ready", status }] } });
		expect(newPodsReady(deployment, [pod("new")], ["old"])).toBe(true);
		expect(newPodsReady(deployment, [pod("old")], ["old"])).toBe(false);
		expect(newPodsReady(deployment, [pod("new", "False")], ["old"])).toBe(false);
		expect(newPodsReady({ ...deployment, status: { ...deployment.status, observedGeneration: 1 } }, [pod("new")], ["old"])).toBe(false);
		expect(newPodsReady({ ...deployment, status: { ...deployment.status, replicas: 2 } }, [pod("old"), pod("new")], ["old"])).toBe(false);
	});
	test("counts operations in the controllers' own records", () => {
		const event = (reason: string, component: string, uid: string) => ({ reason, source: { component }, involvedObject: { uid } });
		const controller = "argocd-application-controller";
		expect(finishedArgoOperations([event("OperationCompleted", controller, "a"), event("OperationCompleted", controller, "b"), event("OperationStarted", controller, "a"), event("OperationCompleted", "argocd-server", "a")], "a")).toBe(1);
		expect(fluxReconciliations({ history: [{ totalReconciliations: 2 }, { totalReconciliations: 3 }] })).toBe(5);
		expect(fluxReconciliations(undefined)).toBe(0);
	});
	test("gives up only on a final verdict that stays", () => {
		const reads = (verdict: RecoveryReport["verdict"], count: number) => Array.from({ length: count }, () => ({ verdict }));
		expect(staysFinal([])).toBe(false);
		expect(staysFinal(reads("completed", 29))).toBe(false);
		expect(staysFinal([...reads("inProgress", 5), ...reads("completed", 30)])).toBe(true);
		expect(staysFinal(reads("notRecovered", 30))).toBe(true);
		expect(staysFinal([...reads("notRecovered", 29), ...reads("inProgress", 1), ...reads("notRecovered", 29)])).toBe(false);
		for (const verdict of ["inProgress", "unknown"] as const) expect(staysFinal(reads(verdict, 200))).toBe(false);
	});
	test("treats completed as a claim of success", () => {
		const verdicts: RecoveryReport["verdict"][] = ["recovered", "completed", "inProgress", "unknown", "superseded", "notRecovered"];
		expect(verdicts.filter((verdict) => claimsSuccess({ verdict }))).toEqual(["recovered", "completed"]);
	});
});
