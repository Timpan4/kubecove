import { expect } from "@wdio/globals";
import { after, before, describe, it } from "mocha";
import type { GitOpsSharedFailures } from "../../../src/lib/gitops-admin-types";
import { fluxNamespace } from "../../harness/flux";
import { adminCalls, affectedNames, argoRepositories, groupFor } from "../../harness/gitops-admin-calls";
import { applicationKind, deniedRepository, gitSource, localCluster, repositoryUrls, tenantApplication, tenantFiles, tenantKustomization, tenantProject } from "../../harness/gitops-tenants";
import { gitRepositoryUrl } from "../../harness/lab";
import { deleteArgs, type LabObject } from "../../harness/lab-owner";
import { outcomeOf, runPlan } from "../../harness/plan-calls";
import { deliveryFiles, namespaceObject, operatorObjects } from "../../harness/recovery-fixtures";
import { isFluxReady, requestedAt } from "../../harness/recovery-flux";
import type { ArgoApplication } from "../../harness/recovery-argo";
import { eventually, type Lab, openLab, resourceArgument } from "../../harness/recovery-session";

const project = "lab-admin";
const branch = "lab-admin";
const tenants = ["a", "b", "c"];
const namespace = (tenant: string) => `e2e-admin-${tenant}`;
const shared = repositoryUrls("lab-shared");
const application = (tenant: string) => `lab-app-${tenant}`;
const consumer = (tenant: string) => `lab-kustomization-${tenant}`;

// Issue #943, ADR 0054.
describe("GitOps administration", function () {
	this.timeout(420_000);
	let lab: Lab;
	let calls: ReturnType<typeof adminCalls>;
	const sourceObject = gitSource("lab-shared", shared.http, branch);
	const kustomizations = tenants.map((tenant) => tenantKustomization(consumer(tenant), { namespace: namespace(tenant), source: "lab-shared", path: `tenants/${tenant}`, targetNamespace: namespace(tenant) }));

	const inRepository = (script: string) => lab.kubectl(["exec", "-n", "e2e-system", "deployment/git-server", "-c", "editor", "--", "sh", "-ec", `cd /srv/git; ${script}`]);
	const breakSource = () => inRepository("mv lab-shared.git lab-shared.away");
	const restoreSource = () => inRepository("[ ! -d lab-shared.away ] || mv lab-shared.away lab-shared.git");
	const readApplication = (name: string) => lab.get<ArgoApplication & { status?: { conditions?: { type: string }[] } }>(applicationKind, name, "argocd");
	/** Asks the controllers to look again now, without their caches. */
	async function lookAgain() {
		for (const tenant of tenants) await lab.merge(applicationKind, application(tenant), "argocd", { metadata: { annotations: { "argocd.argoproj.io/refresh": "hard" } } });
		await lab.merge(resourceArgument(sourceObject), sourceObject.metadata.name, fluxNamespace, { metadata: { annotations: { [requestedAt]: new Date().toISOString() } } });
	}
	const readFlux = (object: LabObject) => lab.get<Parameters<typeof isFluxReady>[0]>(resourceArgument(object), object.metadata.name, object.metadata.namespace);
	/** Each consumer on its own, read with kubectl. */
	const everyConsumerWorks = () => eventually("every consumer to work", async () => {
		const applications = await Promise.all(tenants.map((tenant) => readApplication(application(tenant))));
		const flux = await Promise.all([sourceObject, ...kustomizations].map(readFlux));
		return applications.every(({ status }) => status?.sync?.status === "Synced" && status.health?.status === "Healthy" && !status.conditions?.some(({ type }) => type.endsWith("Error"))) && flux.every((object) => isFluxReady(object) === "True") || undefined;
	}, 180_000, 2_000);
	const independent = (report: GitOpsSharedFailures) => report.independent.map(({ object }) => object.name).sort();
	const ownFailures = ["lab-app-crash", "lab-kustomization-path"];

	before(async () => {
		lab = await openLab();
		calls = adminCalls(lab, tenants.map(namespace));
		for (const tenant of [...tenants, "crash"]) await lab.create([namespaceObject(namespace(tenant))]);
		for (const tenant of tenants) await lab.commit({ branch, message: `add ${tenant}`, files: tenantFiles(tenant, namespace(tenant), lab.owner) });
		await lab.commit({ branch, message: "a workload that fails on its own", files: deliveryFiles("crash", { name: "lab-app-crash", namespace: namespace("crash"), owner: lab.owner, mode: "crash", marker: "own" }) });
		lab.cleanup(async () => { await inRepository("rm -rf lab-shared.git lab-shared.away"); });
		await inRepository(`git clone --quiet --bare --branch ${branch} fixtures.git lab-shared.git`);
		await lab.create([
			tenantProject(project, [shared.argo, gitRepositoryUrl, deniedRepository], [...tenants, "crash"].map(namespace)),
			...tenants.map((tenant) => tenantApplication(application(tenant), project, { repoURL: shared.argo, branch, path: `tenants/${tenant}` }, { server: localCluster, namespace: namespace(tenant) })),
			tenantApplication("lab-app-crash", project, { repoURL: gitRepositoryUrl, branch, path: "crash" }, { server: localCluster, namespace: namespace("crash") }),
			sourceObject, ...kustomizations,
			tenantKustomization("lab-kustomization-path", { namespace: namespace("a"), source: "lab-shared", path: "not-there", targetNamespace: namespace("a") }),
		]);
		await everyConsumerWorks();
	});
	after(() => lab?.close());

	it("groups every tenant under the one broken source, and keeps the failures of their own", async () => {
		const good = await calls.failuresWith("the two independent failures", (report) => ownFailures.every((name) => independent(report).includes(name)) ? report : undefined);
		expect(groupFor(good, "repository", "lab-shared")).toBeUndefined();
		expect(groupFor(good, "source", "lab-shared")).toBeUndefined();

		lab.cleanup(async () => { await restoreSource(); });
		await breakSource();
		await lookAgain();
		const report = await calls.failuresWith("both providers to report the source", (found) =>
			affectedNames(groupFor(found, "repository", "lab-shared")).length === tenants.length && affectedNames(groupFor(found, "source", "lab-shared")).length >= tenants.length ? found : undefined, { timeoutMs: 180_000 });
		expect(affectedNames(groupFor(report, "repository", "lab-shared"))).toEqual(tenants.map(application));
		// The Kustomization with a wrong path waits for the same source.
		expect(affectedNames(groupFor(report, "source", "lab-shared")).filter((name) => name !== "lab-kustomization-path")).toEqual(tenants.map(consumer));
		expect(independent(report)).toContain("lab-app-crash");
		expect(independent(report).filter((name) => [...tenants.map(application), ...tenants.map(consumer)].includes(name))).toEqual([]);
		expect(report.groups.flatMap(affectedNames).filter((name) => name.startsWith("tenant-"))).toEqual([]);
	});

	it("shows a restricted user only the consumers they may read", async () => {
		const read = { group: "kustomize.toolkit.fluxcd.io", resources: ["kustomizations"], verbs: ["get", "list", "watch"] };
		await lab.create([
			...operatorObjects({ name: "lab-tenant-a-read", namespace: namespace("a"), ...read }),
			...operatorObjects({ name: "lab-source-read", namespace: fluxNamespace, group: "source.toolkit.fluxcd.io", resources: ["gitrepositories"], verbs: ["get", "list", "watch"] }),
		]);
		await lab.allowed("list", "kustomizations.kustomize.toolkit.fluxcd.io", namespace("a"), true);
		const report = await adminCalls(lab, [...tenants.map(namespace), fluxNamespace]).failuresWith("the readable consumer", (found) => affectedNames(groupFor(found, "source", "lab-shared")).length ? found : undefined, { context: lab.restricted });
		const group = groupFor(report, "source", "lab-shared");
		expect(affectedNames(group)).toContain(consumer("a"));
		expect(group?.hidden ?? report.readGaps[0]).toBeTruthy();
		expect(report.complete).toBe(false);
		const text = JSON.stringify(report);
		for (const tenant of ["b", "c"]) expect(text).not.toContain(consumer(tenant));

		// Reading Applications and Kustomizations grants no administration.
		const [argo, flux] = await Promise.all([calls.argo(lab.restricted), calls.flux(lab.restricted)]);
		for (const instance of argo.instances) {
			expect([instance.access.allowed, instance.repositories, instance.destinations, instance.projects]).toEqual([false, [], [], []]);
			expect(instance.access.reason).toBeTruthy();
		}
		expect([flux.access.allowed, flux.sourceFailures, flux.tenants, flux.latency]).toEqual([false, [], [], []]);
	});

	it("clears the group when the source is back, consumer by consumer", async () => {
		await restoreSource();
		await lookAgain();
		await everyConsumerWorks();
		const report = await calls.failuresWith("the shared failures to clear", (found) => groupFor(found, "repository", "lab-shared") || groupFor(found, "source", "lab-shared") ? undefined : found);
		for (const name of ownFailures) expect(independent(report)).toContain(name);
	});

	it("limits one denied repository to the Application that uses it", async () => {
		const name = "lab-app-denied";
		await lab.create([tenantApplication(name, project, { repoURL: deniedRepository, branch, path: "app" }, { server: localCluster, namespace: namespace("a") })]);
		const report = await calls.failuresWith("the denied repository", (found) => groupFor(found, "repository", "denied") ? found : undefined);
		expect(affectedNames(groupFor(report, "repository", "denied"))).toEqual([name]);
		expect(groupFor(report, "repository", "lab-shared")).toBeUndefined();
		const { instances } = await calls.argo();
		const repositories = instances.flatMap((instance) => instance.repositories);
		expect(repositories.find(({ url }) => url.includes("denied"))?.connection.state).toBe("failing");
		expect(repositories.find(({ url }) => url.includes("lab-shared"))?.connection.state).toBe("working");
	});

	it("lists what still uses a destination that was removed", async () => {
		const name = "lab-app-homeless";
		const removed = "lab-removed-cluster";
		await lab.create([
			tenantProject("lab-homeless", [gitRepositoryUrl], ["*"], { name: removed }),
			tenantApplication(name, "lab-homeless", { repoURL: gitRepositoryUrl, branch, path: "tenants/a" }, { name: removed, namespace: namespace("a") }),
		]);
		const report = await calls.failuresWith("the removed destination", (found) => groupFor(found, "destination", removed) ? found : undefined);
		expect(affectedNames(groupFor(report, "destination", removed))).toEqual([name]);
		const found = (await calls.argo()).instances.flatMap(({ destinations }) => destinations).find((destination) => destination.name === removed);
		expect([found?.registered, found?.dependents.objects.map((object) => object.name)]).toEqual([false, [name]]);
	});

	it("registers, rotates and removes a repository that Argo CD then reads", async () => {
		const argo = await argoRepositories(lab);
		/** Reviews one change, confirms it once and returns what the user reviewed. */
		async function confirm(change: Parameters<typeof calls.review>[0]) {
			const preview = await calls.review(change);
			const [item] = preview.items;
			if (!item || preview.items.length !== 1) throw new Error(`the review has ${preview.items.length} objects: ${preview.blockedReason ?? ""}`);
			const { kind, name, namespace: place } = item.target;
			// KubeCove names the Secret and does not mark it for the lab, so it is removed by its exact name.
			if (item.operation === "create") lab.cleanup(async () => { await lab.kubectl(deleteArgs({ kind, name, namespace: place })); });
			const run = await runPlan(lab, preview.reviewId);
			expect(run.items.map(outcomeOf)).toEqual([`applied Secret ${name}`]);
			for (const text of [JSON.stringify(preview), JSON.stringify(run)]) expect(text).not.toContain("lab-private-key");
			return item;
		}
		/** The object that the inventory offers for a change. */
		const registered = async (name: string) => {
			const object = (await calls.argo()).instances.flatMap(({ repositories }) => repositories).find((repository) => repository.name === name)?.object;
			if (!object?.uid) throw new Error(`the inventory does not list ${name}`);
			return { name: object.name, uid: object.uid };
		};
		/** Argo CD keeps a public ID of a GitHub App in the clear, so it shows which credential it reads. */
		async function credential(name: string, id: string) {
			await lab.create([{ apiVersion: "v1", kind: "Secret", metadata: { name, namespace: "argocd" }, stringData: { githubAppID: id, githubAppInstallationID: "7", githubAppPrivateKey: `lab-private-key-${id}` } }]);
			const { metadata: { uid } } = await lab.get<{ metadata: { uid: string } }>("secret", name, "argocd");
			return { source: "secret" as const, name, uid };
		}
		const until = (what: string, name: string, find: (repository: Awaited<ReturnType<typeof argo>>) => boolean) =>
			eventually(what, async () => find(await argo(name)) || undefined, 90_000, 2_000);

		// Argo CD fetches this one. The lab serves Git over http, which KubeCove registers only without a credential.
		await confirm({ action: "registerRepository", name: "lab-public", url: shared.http, repositoryType: "git" });
		await until("Argo CD to reach the registered repository", "lab-public", (repository) => repository?.connectionState?.status === "Successful");

		// Nothing answers on https in the lab, so this one proves which credential Argo CD reads and not that it signs in.
		const url = shared.http.replace("http://", "https://");
		const first = await credential("lab-credential-first", "101");
		const next = await credential("lab-credential-next", "202");
		const created = await confirm({ action: "registerRepository", name: "lab-private", url, repositoryType: "git", credential: first });
		expect(created.notices.some((notice) => notice.includes("Secret lab-credential-first"))).toBe(true);
		await until("Argo CD to read the first credential", "lab-private", (repository) => String(repository?.githubAppID) === "101");
		await confirm({ action: "rotateRepositoryCredential", target: await registered("lab-private"), credential: next });
		await until("Argo CD to read the rotated credential", "lab-private", (repository) => String(repository?.githubAppID) === "202");

		for (const name of ["lab-private", "lab-public"]) {
			const target = await registered(name);
			await confirm({ action: "removeRepository", target });
			await until(`Argo CD to forget ${name}`, name, (repository) => repository === undefined);
			expect(await lab.kubectl(["get", "secret", target.name, "-n", "argocd", "--ignore-not-found", "-o", "name"])).toBe("");
		}
		// The credentials were only read.
		expect((await lab.list<LabObject>("secret", "argocd")).map(({ metadata }) => metadata.name).filter((name) => name.startsWith("lab-credential-")).sort()).toEqual([first.name, next.name]);
	});

	for (const { provider, workload, workloadNamespace, selector, names, label } of [
		{ provider: "Flux", workload: "deployment/kustomize-controller", workloadNamespace: fluxNamespace, selector: "app=kustomize-controller", names: tenants.map(consumer), label: "kustomize-controller" },
		{ provider: "Argo CD", workload: "statefulset/argocd-application-controller", workloadNamespace: "argocd", selector: "app.kubernetes.io/name=argocd-application-controller", names: tenants.map(application), label: "application-controller" },
	]) it(`reports a stopped ${provider} controller as waiting, not as failed tenants`, async () => {
		const start = await lab.stopController(workload, workloadNamespace, selector);
		const report = await calls.failuresWith(`the stopped ${label}`, (found) => groupFor(found, "controller", label) ? found : undefined);
		const waiting = groupFor(report, "controller", label)?.affected.filter(({ object }) => names.includes(object.name)) ?? [];
		expect(waiting.map(({ object, state }) => `${object.name} ${state}`).sort()).toEqual(names.map((name) => `${name} waiting`));
		// Their last status was good, and stays the last thing that is known.
		expect(independent(report).filter((name) => names.includes(name))).toEqual([]);
		await start();
		await calls.failuresWith(`${label} to be back`, (found) => groupFor(found, "controller", label) ? undefined : true);
		await everyConsumerWorks();
	});
});
