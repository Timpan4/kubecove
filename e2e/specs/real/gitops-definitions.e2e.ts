import { expect } from "@wdio/globals";
import { after, before, describe, it } from "mocha";
import type { JsonObject } from "../../../src/lib/types";
import type { LabObject } from "../../harness/lab-owner";
import { fluxNamespace } from "../../harness/flux";
import { gitHttpUrl } from "../../harness/git-http";
import { definitionCalls, observed, predicted, snapshotOf } from "../../harness/gitops-definition-calls";
import { applicationKind, gitSource, refuseUpdates, tenantApplication, tenantFiles, tenantKustomization, tenantProject, tenantSet } from "../../harness/gitops-tenants";
import { gitRepositoryUrl, tenantApplicationNames } from "../../harness/lab";
import { outcomeOf, runPlan } from "../../harness/plan-calls";
import { connectLabArgo } from "../../harness/recovery-argo";
import { namespaceObject } from "../../harness/recovery-fixtures";
import { isFluxReady } from "../../harness/recovery-flux";
import { eventually, type Lab, openLab, refusal, resourceArgument, throughout } from "../../harness/recovery-session";

const at = <T>(object: LabObject) => {
	// SAFETY: each caller names the spec of the kind that the fixture made.
	return object.spec as T;
};
const configMapOf = (tenant: string) => `tenant-${tenant}`;

// Issue #940, ADR 0051.
describe("an ApplicationSet definition", function () {
	this.timeout(300_000);
	const name = "lab-tenants";
	const generated = "lab-git-tenants";
	const branch = "lab-defs-argo";
	const files = "lab-defs-git";
	type SetSpec = { generators: [{ list: { elements: { name: string }[] } }]; template: { spec: { source: { kustomize: { commonAnnotations: Record<string, string> } } } } };
	const elements = (...tenants: string[]) => [{ list: { elements: tenants.map((tenant) => ({ name: tenant })) } }];
	const namespace = (tenant: string) => `${name}-${tenant}`;
	const set = tenantSet(name, { project: name, branch, generators: elements("a", "b", "c"), tier: "one" });
	let lab: Lab;
	let calls: ReturnType<typeof definitionCalls>;

	const applications = () => lab.list<LabObject>(applicationKind, "argocd");
	const childrenOf = async (parent: string) => snapshotOf((await applications()).filter(({ metadata }) => metadata.name.startsWith(`${parent}-`)));
	const others = async () => snapshotOf((await applications()).filter(({ metadata }) => tenantApplicationNames.some((tenant) => tenant === metadata.name)));
	const delivered = (tenant: string) => lab.kubectl(["get", "configmap", configMapOf(tenant), "-n", namespace(tenant), "--ignore-not-found", "-o", "jsonpath={.metadata.annotations.e2e\\.kubecove\\.io/tier}"]);

	before(async () => {
		lab = await openLab();
		calls = definitionCalls(lab);
		for (const tenant of ["a", "b", "c", "d", "e"]) {
			await lab.create([namespaceObject(namespace(tenant))]);
			await lab.commit({ branch, message: `add ${tenant}`, files: tenantFiles(tenant, namespace(tenant), lab.owner) });
		}
		// Long before its generator needs it: Argo CD caches the branches, and waits three minutes after a generator error.
		await lab.commit({ branch: files, message: "two tenants", files: { ...tenantFiles("b", namespace("b"), lab.owner), ...tenantFiles("c", namespace("c"), lab.owner) } });
		await lab.create([tenantProject(name, [gitRepositoryUrl], ["a", "b", "c", "d", "e"].map(namespace))]);
		// Runs after the ApplicationSets are gone. The Applications need their project to finish.
		lab.cleanup(async () => { await eventually("the generated Applications to be gone", async () => Object.keys({ ...await childrenOf(name), ...await childrenOf(generated) }).length === 0 || undefined, 120_000); });
		await lab.create([set]);
		await eventually("the first tenants", async () => (await Promise.all(["a", "b", "c"].map(delivered))).every((tier) => tier === "one") || undefined, 180_000);
	});
	after(() => lab?.close());

	/** Applies one edit and compares the preview with what Argo CD then did. */
	async function change(edit: (spec: SetSpec) => void, settled: () => Promise<boolean>) {
		const [before, untouched] = [await childrenOf(name), await others()];
		const preview = await calls.apply(() => calls.edited([set], (draft) => edit(at<SetSpec>(draft))));
		expect([preview.generation?.evaluator, preview.targetsComplete]).toEqual(["local", true]);
		await eventually("the ApplicationSet to follow", async () => await settled() || undefined, 120_000);
		const effects = observed(before, await childrenOf(name));
		expect(predicted(preview, "child")).toEqual(effects);
		expect(observed(untouched, await others())).toEqual(Object.fromEntries(tenantApplicationNames.map((tenant) => [tenant, "unchanged"])));
		return effects;
	}

	it("adds a tenant and leaves the others alone", async () => {
		const effects = await change((spec) => { spec.generators[0].list.elements.push({ name: "d" }); }, async () => await delivered("d") === "one");
		expect(effects).toEqual({ [namespace("a")]: "unchanged", [namespace("b")]: "unchanged", [namespace("c")]: "unchanged", [namespace("d")]: "added" });
	});

	it("shows one shared value as a change of every tenant", async () => {
		const effects = await change((spec) => { spec.template.spec.source.kustomize.commonAnnotations = { "e2e.kubecove.io/tier": "two" }; },
			async () => (await Promise.all(["a", "b", "c", "d"].map(delivered))).every((tier) => tier === "two"));
		expect(new Set(Object.values(effects))).toEqual(new Set(["changed"]));
	});

	it("removes one tenant and what it delivered", async () => {
		const effects = await change((spec) => { spec.generators[0].list.elements = spec.generators[0].list.elements.filter((element) => element.name !== "a"); },
			async () => !(await delivered("a")) && !(namespace("a") in await childrenOf(name)));
		expect(effects).toEqual({ [namespace("a")]: "removed", [namespace("b")]: "unchanged", [namespace("c")]: "unchanged", [namespace("d")]: "unchanged" });
		expect(await delivered("b")).toBe("two");
	});

	it("writes nothing when the generator changed after the review", async () => {
		const intent = await calls.edited([set], (draft) => { at<SetSpec>(draft).generators[0].list.elements.push({ name: "e" }); });
		const { plan } = await calls.review(intent, await calls.preview(intent));
		expect(plan.reviewId).toBeTruthy();
		// Another operator removes a tenant first.
		await lab.merge(resourceArgument(set), name, "argocd", { spec: { generators: elements("b", "c") } });
		await eventually("tenant d to be gone", async () => !(namespace("d") in await childrenOf(name)) || undefined);
		expect(await refusal(runPlan(lab, plan.reviewId))).toMatch(/nothing was written/i);
		await throughout(8_000, async () => { expect(Object.keys(await childrenOf(name)).sort()).toEqual([namespace("b"), namespace("c")]); });
	});

	it("refuses a destination that the project does not allow", async () => {
		const outside = tenantApplication("lab-outside", name, { repoURL: gitRepositoryUrl, branch, path: "tenants/a" }, { server: "https://kubernetes.default.svc", namespace: "kube-system" });
		const preview = await calls.preview(calls.written(outside));
		expect(preview.issues.filter(({ severity }) => severity === "error")).not.toEqual([]);
		expect(preview.directBlockedReason).toBeTruthy();
	});

	it("needs the Argo CD server for a Git generator, and refuses its stale result", async () => {
		const gitSet = tenantSet(generated, { project: name, branch: files, tier: "one", sync: false, generators: [{ git: { repoURL: gitRepositoryUrl, revision: files, files: [{ path: "tenants/*/tenant.json" }], requeueAfterSeconds: 5 } }] });
		await lab.create([gitSet]);
		await eventually("the Git generator", async () => {
			if (Object.keys(await childrenOf(generated)).length === 2) return true;
			throw new Error(JSON.stringify((await lab.get<LabObject & { status?: JsonObject }>(resourceArgument(gitSet), generated, "argocd")).status?.conditions));
		}, 120_000);
		const intent = await calls.edited([gitSet], (draft) => { at<SetSpec>(draft).template.spec.source.kustomize.commonAnnotations = { "e2e.kubecove.io/tier": "two" }; });

		const alone = await calls.preview(intent);
		expect([alone.generation?.evaluator, alone.targetsComplete]).toEqual(["needsServer", false]);
		expect(alone.partial.map(({ kind }) => kind)).toContain("needsServer");
		expect(Object.values(predicted(alone, "child"))).not.toContain("unchanged");

		const connection = await connectLabArgo(lab, "e2e-definitions");
		const previewed = await calls.preview(intent, connection);
		expect([previewed.generation?.evaluator, previewed.targetsComplete]).toEqual(["argoServer", true]);
		expect(predicted(previewed, "child")).toEqual({ [`${generated}-b`]: "changed", [`${generated}-c`]: "changed" });
		const { plan } = await calls.review(intent, previewed, connection);
		const live = await calls.read(gitSet);
		await lab.commit({ branch: files, message: "a third tenant", files: tenantFiles("d", namespace("d"), lab.owner) });
		await eventually("the third tenant", async () => Object.keys(await childrenOf(generated)).length === 3 || undefined, 120_000);
		expect(await refusal(runPlan(lab, plan.reviewId))).toMatch(/nothing was written/i);
		expect((await calls.read(gitSet)).spec).toEqual(live.spec);
	});
});

describe("a Flux source with several consumers", function () {
	this.timeout(300_000);
	const branch = "lab-defs-flux";
	const next = "lab-defs-flux-next";
	const shared = "lab-shared";
	const unrelated = "lab-unrelated";
	const namespace = (tenant: string) => `e2e-defs-${tenant}`;
	const consumer = (tenant: string, source = shared) => tenantKustomization(`lab-consumer-${tenant}`, { source, path: `tenants/${tenant}`, targetNamespace: namespace(tenant) });
	const source = gitSource(shared, gitHttpUrl, branch);
	type FluxLive = LabObject & { status?: { lastAppliedRevision?: string; conditions?: { type: string; status: string }[] } };
	let lab: Lab;
	let calls: ReturnType<typeof definitionCalls>;

	const revisions = async () => Object.fromEntries((await lab.list<FluxLive>(resourceArgument(consumer("a")), fluxNamespace)).filter(({ metadata }) => metadata.name.startsWith("lab-consumer-")).map(({ metadata, status }) => [metadata.name, status?.lastAppliedRevision ?? ""]));
	const uidOf = (tenant: string) => lab.kubectl(["get", "configmap", configMapOf(tenant), "-n", namespace(tenant), "--ignore-not-found", "-o", "jsonpath={.metadata.uid}"]);
	const ready = (object: LabObject) => eventually(`${object.metadata.name} to be ready`, async () => isFluxReady(await lab.get(resourceArgument(object), object.metadata.name, fluxNamespace)) === "True" || undefined, 120_000);

	before(async () => {
		lab = await openLab();
		calls = definitionCalls(lab);
		for (const tenant of ["a", "b", "c", "d"]) {
			await lab.create([namespaceObject(namespace(tenant))]);
			for (const target of [branch, next]) await lab.commit({ branch: target, message: `add ${tenant}`, files: tenantFiles(tenant, namespace(tenant), lab.owner) });
		}
		await lab.create([source, gitSource(unrelated, gitHttpUrl, branch), consumer("a"), consumer("b"), consumer("c", unrelated)]);
		await Promise.all(["a", "b", "c"].map((tenant) => ready(consumer(tenant))));
	});
	after(() => lab?.close());

	it("adds a consumer without touching the others", async () => {
		const added = consumer("d");
		// KubeCove creates it, so cleanup has to accept an object without this run's marker.
		lab.cleanup(async () => { await lab.kubectl(["delete", resourceArgument(added), added.metadata.name, "-n", fluxNamespace, "--ignore-not-found", "--wait=true", "--timeout=60s"]); });
		const before = await Promise.all(["a", "b", "c"].map(uidOf));
		const preview = await calls.apply(async () => calls.written(added));
		expect(predicted(preview, "definition")).toEqual({ [added.metadata.name]: "added" });
		await ready(added);
		expect(await uidOf("d")).toBeTruthy();
		expect(await Promise.all(["a", "b", "c"].map(uidOf))).toEqual(before);
	});

	it("names every consumer of a changed source, and no other", async () => {
		const before = await revisions();
		const preview = await calls.apply(() => calls.edited([source], (draft) => { at<{ ref: { branch: string } }>(draft).ref = { branch: next }; }));
		await eventually("the consumers to follow", async () => Object.values(await revisions()).filter((revision) => revision.startsWith(`${next}@`)).length === 3 || undefined, 180_000);
		const now = await revisions();
		const moved = Object.keys(now).filter((name) => now[name] !== before[name]).sort();
		expect(moved).toEqual(["a", "b", "d"].map((tenant) => consumer(tenant).metadata.name));
		const consumers = predicted(preview, "consumer");
		expect(Object.keys(consumers)).toEqual(moved);
		expect(Object.values(consumers)).not.toContain("unchanged");
		// Before Flux fetched the branch, nobody can know the exact result.
		expect(preview.steps.length).toBeGreaterThan(1);
	});

	it("removes one consumer with what it delivered, and keeps it on request", async () => {
		const [removed, kept] = [consumer("a"), consumer("b")];
		const keptUid = await uidOf("b");
		const cascade = await calls.preview(await calls.retired(removed, "cascade"));
		const outcome = (mode: string) => cascade.retirement?.outcomes.find((candidate) => candidate.mode === mode);
		expect(outcome("cascade")?.removed.map(({ kind, name }) => `${kind}/${name}`)).toEqual([`ConfigMap/${configMapOf("a")}`]);
		expect(outcome("orphan")?.removed).toEqual([]);
		await calls.apply(() => calls.retired(removed, "cascade"));
		await eventually("tenant a to be gone", async () => !(await uidOf("a")) || undefined);
		// The default policy would prune, so the first step only changes the policy. The second one deletes.
		await calls.apply(() => calls.retired(kept, "orphan"));
		expect(at<{ deletionPolicy?: string }>(await calls.read(kept)).deletionPolicy).toBe("Orphan");
		await calls.apply(() => calls.retired(kept, "orphan"));
		await eventually("consumer b to be gone", async () => !(kept.metadata.name in await revisions()) || undefined);
		await throughout(8_000, async () => { expect(await uidOf("b")).toBe(keptUid); });
		expect(Object.keys(await revisions()).sort()).toEqual(["c", "d"].map((tenant) => consumer(tenant).metadata.name));
	});

	it("reports what a stopped Plan changed and what it did not", async () => {
		const objects = [consumer("c", unrelated), consumer("d")];
		const intent = await calls.edited(objects, (draft) => { at<{ interval: string }>(draft).interval = "45m"; });
		const { plan } = await calls.review(intent, await calls.preview(intent));
		const last = plan.items.at(-1);
		if (plan.items.length !== 2 || !last) throw new Error("the Plan does not have one item for each definition");
		const [policy, probe] = ["lab-refuse-update", "50m"];
		await lab.create(refuseUpdates(policy, { group: "kustomize.toolkit.fluxcd.io", version: "v1", resource: "kustomizations", object: last.target.name, probe }));
		const change = JSON.stringify({ spec: { interval: probe } });
		await eventually("the policy to work", async () => {
			const answer = await lab.kubectl(["patch", "kustomization.v1.kustomize.toolkit.fluxcd.io", last.target.name, "-n", fluxNamespace, "--type=merge", "--dry-run=server", "-p", change]).catch(String);
			return answer.includes("the lab refuses this update") || undefined;
		});
		const run = await runPlan(lab, plan.reviewId);
		expect(run.state).toBe("partial");
		expect(run.items.map(outcomeOf)).toEqual([`applied Kustomization ${plan.items[0]?.target.name}`, `failed Kustomization ${last.target.name}`]);
		expect(run.items[1]?.message).toBeTruthy();
		const intervals = await Promise.all(plan.items.map(async ({ target }) => at<{ interval: string }>(await lab.get(resourceArgument(target), target.name, fluxNamespace)).interval));
		expect(intervals).toEqual(["45m", "30m"]);
		// The review is used up, also after a partial run.
		await refusal(runPlan(lab, plan.reviewId));
	});

	it("shows a preview with a missing substitution as partial", async () => {
		const draft = consumer("d");
		const postBuild = { substituteFrom: [{ kind: "ConfigMap", name: "lab-not-there" }] };
		const preview = await calls.preview(calls.written({ ...draft, spec: { ...draft.spec, postBuild } }));
		expect(preview.partial.map(({ kind }) => kind)).toContain("missingSubstitution");
		// The edited definition itself is known. What it would deliver is not.
		expect(preview.differences.filter(({ object, basis, afterYaml }) => object.kind !== draft.kind && basis === "localRender" && afterYaml)).toEqual([]);
	});
});
