import { expect } from "@wdio/globals";
import { randomUUID } from "node:crypto";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, describe, it } from "mocha";
import type { HelmOperationIntent, HelmOperationRun } from "../../../src/lib/helm-operations-types";
import { type PackedChart, packChart, publishRepository } from "../../harness/chart-archive";
import { fluxNamespace } from "../../harness/flux";
import { applicationKind, localCluster } from "../../harness/gitops-tenants";
import { helm, helmCalls, helmHistory } from "../../harness/helm-calls";
import { inCluster, providerNamespace, providerServices } from "../../harness/provider-lab";
import type { ArgoApplication } from "../../harness/recovery-argo";
import { namespaceObject } from "../../harness/recovery-fixtures";
import { isFluxReady } from "../../harness/recovery-flux";
import { eventually, type Lab, openLab, refusal } from "../../harness/recovery-session";

const namespace = "e2e-helm";
const direct = "lab-direct";
const crd = "labwidgets.e2e.kubecove.io";
const repository = "lab";
const password = `lab-${randomUUID()}`;
const values = (marker: string, more = "") => `marker: ${marker}\npassword: ${password}\n${more}`;
const plain = (digest: string | undefined) => digest?.replace(/^sha256:/, "");

// ADR 0050, issue #883. The order matters: each test continues from the revision the last one left.
describe("Helm releases", function () {
	this.timeout(420_000);
	let lab: Lab;
	let calls: ReturnType<typeof helmCalls>;
	let release: ReturnType<ReturnType<typeof helmCalls>["release"]>;
	let chartPort: number;
	let first: PackedChart;
	let second: PackedChart;
	let files: string;

	const marker = async () => (await lab.get<{ data: { marker: string } }>("configmap", direct, namespace)).data.marker;
	const latest = async () => (await helmHistory(direct, namespace)).at(-1);
	const upgrade = (chartDigest: string, valuesYaml: string, expectedRevision: number): HelmOperationIntent => ({ operation: "upgrade", chartDigest, valuesYaml, valuesMode: "merge", expectedRevision });
	const chartFile = (chart: PackedChart) => join(files, `${chart.name}-${chart.version}.tgz`);
	function expectApplied({ state, record, items, hooks, message }: HelmOperationRun, revision: number) {
		expect([state, record.revision, record.status, record.state]).toEqual(["completed", revision, "deployed", "applied"]);
		expect([...items, ...hooks].filter((item) => item.state !== "applied" && item.state !== "unchanged")).toEqual([]);
		expect(message).toBeTruthy();
	}

	before(async () => {
		lab = await openLab();
		calls = helmCalls(lab);
		release = calls.release(direct, namespace);
		files = await mkdtemp(join(tmpdir(), "kubecove-charts-"));
		lab.cleanup(() => rm(files, { recursive: true, force: true }));
		[first, second] = await Promise.all([packChart("1.0.0"), packChart("1.1.0")]);
		await Promise.all([first, second].map((chart) => writeFile(chartFile(chart), chart.archive)));
		// Nobody owns the chart's CRD, and Helm never removes one.
		expect(await lab.kubectl(["get", "crd", crd, "--ignore-not-found", "-o", "name"])).toBe("");
		lab.cleanup(async () => { await lab.kubectl(["delete", "crd", crd, "--ignore-not-found"]); });
		await lab.create([namespaceObject(namespace)]);
		// Flux and Argo CD read this repository inside the cluster. KubeCove gets its charts as picked files.
		chartPort = await lab.forward(providerServices.charts, providerNamespace);
		await publishRepository(`http://127.0.0.1:${chartPort}`, repository, [first, second]);
	});
	after(() => lab?.close());

	it("refuses chart sources on loopback, by address and by name", async () => {
		const privateAddress = "Lab source leads to a private address. The KubeCove server does not connect to those.";
		for (const scheme of ["https", "oci"]) {
			expect(await refusal(calls.approve("Lab source", `${scheme}://127.0.0.1:${chartPort}/${repository}`))).toContain(privateAddress);
			// A name is looked up only when the user asks for something from it.
			const named = await calls.approve("Lab source", `${scheme}://localhost:${chartPort}/${repository}`);
			expect(await refusal(named.versions(first.name))).toContain(privateAddress);
			expect(await refusal(named.fetch(first.name, first.version))).toContain(privateAddress);
		}
	});

	it("installs a release from a picked chart file, with its CRD and hook", async () => {
		const missing = await release.state();
		expect([missing.status, missing.revisions, missing.owners]).toEqual(["notInstalled", [], []]);
		// Without the engine nothing below can work, and this names the reason.
		expect([missing.engine.available, missing.engine.reason]).toEqual([true, undefined]);

		const chart = await calls.load(first);
		// Nobody published a digest for a picked file.
		expect([plain(chart.digest), chart.digestVerified, chart.crds]).toEqual([first.digest, false, [`${first.name}/crds/labwidgets.yaml`]]);

		const review = await release.preview({ operation: "install", chartDigest: chart.digest, valuesYaml: values("installed"), createNamespace: false });
		expect(review.crds.map(({ name, state }) => [name, state])).toEqual([[crd, "create"]]);
		expect(review.hooks.map(({ event, target }) => [event, target.kind, target.name])).toEqual([["preInstall", "Job", `${direct}-pre-install`]]);
		expect(review.items.map(({ target }) => target.kind).sort()).toEqual(["ConfigMap", "Deployment", "Secret"]);
		// A review writes nothing.
		expect(await lab.kubectl(["get", "secret,configmap,job", "-n", namespace, "-l", `app.kubernetes.io/name=${direct}`, "-o", "name"])).toBe("");
		expect(await lab.kubectl(["get", "crd", crd, "--ignore-not-found", "-o", "name"])).toBe("");

		expectApplied(await release.run(review), 1);
		await lab.kubectl(["rollout", "status", `deployment/${direct}`, "-n", namespace, "--timeout=120s"]);
		expect(await marker()).toBe("installed");
		// The pinned Helm reads the record that KubeCove wrote.
		const [revision] = await helmHistory(direct, namespace);
		expect([revision?.revision, revision?.status, revision?.chart]).toEqual([1, "deployed", `${first.name}-${first.version}`]);
		expect(JSON.parse(await helm(["get", "values", direct, "-n", namespace, "-o", "json"]))).toEqual({ marker: "installed", password });
		expect((await lab.get<{ status: { succeeded?: number } }>("job", `${direct}-pre-install`, namespace)).status.succeeded).toBe(1);
	});

	it("refuses a review once somebody else moved the release", async () => {
		const { digest } = await calls.load(second);
		const review = await release.preview(upgrade(digest, values("stale"), 1));
		await helm(["upgrade", direct, chartFile(first), "-n", namespace, "--reuse-values", "--set", "marker=elsewhere", "--wait", "--timeout=120s"]);
		expect(await refusal(release.start(review))).toBeTruthy();
		expect(await release.refused(upgrade(digest, values("stale"), 1))).toBeTruthy();
		expect([(await latest())?.revision, await marker()]).toEqual([2, "elsewhere"]);
	});

	it("upgrades and keeps the values that were not named", async () => {
		const { digest } = await calls.load(second);
		expect(plain(digest)).toBe(second.digest);
		const review = await release.preview(upgrade(digest, "marker: upgraded\n", 2));
		expect([review.fromRevision, review.newRevision, review.chartBefore?.version, review.chartAfter?.version]).toEqual([2, 3, first.version, second.version]);
		expect(review.values.map(({ path, before: old, after: next }) => [path, old, next])).toEqual([["marker", "elsewhere", "upgraded"]]);
		expect(review.crds.map(({ state }) => state)).toEqual(["kept"]);
		expect(review.hooks.map(({ event }) => event)).toEqual(["preUpgrade"]);
		expectApplied(await release.run(review), 3);
		expect(await marker()).toBe("upgraded");
		expect(JSON.parse(await helm(["get", "values", direct, "-n", namespace, "-o", "json"]))).toEqual({ marker: "upgraded", password });
		expect((await helmHistory(direct, namespace)).map(({ status }) => status)).toEqual(["superseded", "superseded", "deployed"]);
	});

	it("keeps a review on the digest it named when the same version has other content", async () => {
		const old = await calls.load(second);
		const changed = await packChart(second.version, "published again");
		const again = await calls.load(changed);
		expect([again.chart.version, plain(again.digest)]).toEqual([second.version, changed.digest]);
		const review = await release.preview(upgrade(old.digest, "marker: pinned\n", 3));
		expect(plain(review.chartDigest)).toBe(second.digest);
		// A digest that this session never loaded names nothing.
		expect(await release.refused(upgrade(old.digest.replace(second.digest, "0".repeat(64)), "marker: unknown\n", 3))).toBeTruthy();
		expect((await latest())?.revision).toBe(3);
	});

	it("stops at a failing hook, records the failure and changes no object", async () => {
		const { digest } = await calls.load(second);
		expect(plain(digest)).toBe(second.digest);
		const run = await release.run(await release.preview(upgrade(digest, "marker: broken\ncheck: fail\n", 3)));
		expect(run.state).not.toBe("completed");
		expect(run.hooks.map(({ state, message }) => [state, Boolean(message)])).toEqual([["failed", true]]);
		// The Secret is the same in both charts, so its write was never planned.
		expect(run.items.map(({ target, state }) => `${target.kind} ${state}`).sort()).toEqual(["ConfigMap notStarted", "Deployment notStarted", "Secret unchanged"]);
		expect([run.record.revision, run.record.status]).toEqual([4, "failed"]);
		expect([await marker(), (await latest())?.status]).toEqual(["upgraded", "failed"]);
		expect((await release.state()).status).toBe("failed");
	});

	it("rolls back to an earlier revision as a new one", async () => {
		const review = await release.preview({ operation: "rollback", toRevision: 1, expectedRevision: 4 });
		expect([review.chartAfter?.version, review.newRevision, review.hooks]).toEqual([first.version, 5, []]);
		expectApplied(await release.run(review), 5);
		expect(await marker()).toBe("installed");
		expect(await latest()).toMatchObject({ revision: 5, status: "deployed", chart: `${first.name}-${first.version}` });
		const { revisions, currentRevision } = await release.state();
		expect([currentRevision, revisions.map(({ revision }) => revision)]).toEqual([5, [5, 4, 3, 2, 1]]);
	});

	it("warns when Flux or Argo CD also manages the release", async () => {
		const charts = `http://${inCluster(providerServices.charts)}/${repository}`;
		const flux = "lab-flux";
		const argo = "lab-argo";
		// The Argo CD release starts as a direct one, because Argo CD writes no release record of its own.
		lab.cleanup(async () => { await helm(["uninstall", argo, "-n", namespace, "--ignore-not-found"]); });
		await helm(["install", argo, chartFile(first), "-n", namespace, "--set", "marker=direct", "--wait", "--timeout=120s"]);
		const source = { apiVersion: "source.toolkit.fluxcd.io/v1", kind: "HelmRepository", metadata: { name: "lab-charts", namespace: fluxNamespace }, spec: { interval: "30m", url: charts } };
		await lab.create([
			source,
			{
				apiVersion: "helm.toolkit.fluxcd.io/v2", kind: "HelmRelease", metadata: { name: flux, namespace: fluxNamespace },
				spec: { interval: "30m", timeout: "2m", releaseName: flux, targetNamespace: namespace, storageNamespace: namespace, values: { marker: "flux" }, chart: { spec: { chart: first.name, version: first.version, sourceRef: { kind: source.kind, name: source.metadata.name } } } },
			},
			{
				apiVersion: "argoproj.io/v1alpha1", kind: "AppProject", metadata: { name: argo, namespace: "argocd" },
				spec: { sourceRepos: [charts], destinations: [{ server: localCluster, namespace }], clusterResourceWhitelist: [], namespaceResourceWhitelist: [["", "ConfigMap"], ["", "Secret"], ["apps", "Deployment"], ["batch", "Job"]].map(([group = "", kind = ""]) => ({ group, kind })) },
			},
			{
				apiVersion: "argoproj.io/v1alpha1", kind: "Application", metadata: { name: argo, namespace: "argocd" },
				spec: { project: argo, source: { repoURL: charts, chart: first.name, targetRevision: first.version, helm: { releaseName: argo, skipCrds: true, valuesObject: { marker: "argo" } } }, destination: { server: localCluster, namespace }, syncPolicy: { automated: {} } },
			},
		]);
		await eventually("both controllers to deliver the chart", async () => {
			const [helmRelease, application] = await Promise.all([
				lab.get<Parameters<typeof isFluxReady>[0]>("helmrelease.v2.helm.toolkit.fluxcd.io", flux, fluxNamespace), lab.get<ArgoApplication>(applicationKind, argo, "argocd"),
			]);
			return isFluxReady(helmRelease) === "True" && application.status?.sync?.status === "Synced" || undefined;
		}, 180_000, 2_000);

		const { digest } = await calls.load(second);
		for (const { name, controller, kind } of [{ name: flux, controller: "flux", kind: "HelmRelease" }, { name: argo, controller: "argoCd", kind: "Application" }]) {
			const owned = calls.release(name, namespace);
			const { owners, currentRevision } = await owned.state();
			expect(owners.map((owner) => [owner.controller, owner.object.kind, owner.object.name])).toEqual([[controller, kind, name]]);
			expect(currentRevision).toBe(1);
			const review = await owned.preview(upgrade(digest, "marker: direct\n", 1));
			expect(review.owners.map(({ object, message, durableSource }) => [object.name, Boolean(message), Boolean(durableSource)])).toEqual([[name, true, true]]);
			expect((await helmHistory(name, namespace)).length).toBe(1);
		}
		// The same chart without a controller has no warning.
		expect((await release.state()).owners).toEqual([]);
	});

	it("uninstalls the release and leaves its CRD", async () => {
		const review = await release.preview({ operation: "uninstall", expectedRevision: 5, keepHistory: false });
		expect(review.items.map(({ operation, target }) => `${operation} ${target.kind}`).sort()).toEqual(["delete ConfigMap", "delete Deployment", "delete Secret"]);
		const run = await release.run(review);
		expect([run.state, run.record.status]).toEqual(["completed", "notInstalled"]);
		expect(await lab.kubectl(["get", "deployment,configmap,secret", direct, "-n", namespace, "--ignore-not-found", "-o", "name"])).toBe("");
		expect(await lab.kubectl(["get", "secret", "-n", namespace, "-l", `owner=helm,name=${direct}`, "-o", "name"])).toBe("");
		expect(await lab.kubectl(["get", "crd", crd, "-o", "name"])).toContain(crd);
		expect((await release.state()).status).toBe("notInstalled");
	});

	it("never sent the password to the client", () => {
		expect(calls.answers.length).toBeGreaterThan(20);
		const encoded = Buffer.from(password).toString("base64");
		expect(calls.answers.filter((answer) => answer.includes(password) || answer.includes(encoded)).length).toBe(0);
		// Its path stays visible, so the reader knows that the value is withheld.
		expect(calls.answers.some((answer) => /"path":"password"[^}]*"redacted":true/.test(answer))).toBe(true);
	});
});
