import { mkdtemp, mkdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { expect } from "@wdio/globals";
import { after, before, describe, it } from "mocha";
import { stringify } from "yaml";
import type { PlanInputFile, PlanIntent, PlanPreview } from "../../../src/lib/plans-types";
import { listPlanRuns, startPlan, stopPlanRun } from "../../../src/lib/tauri-plans";
import type { JsonObject } from "../../../src/lib/types";
import type { LabObject } from "../../harness/lab-owner";
import { configObject, grant, manifestFile, workloadObject } from "../../harness/nodes-fixtures";
import { itemFor, outcomeFor } from "../../harness/plan-proof";
import { notConfirmable, planDriver } from "../../harness/plan-session";
import { namespaceObject } from "../../harness/recovery-fixtures";
import { eventually, type Lab, openLab, refusal, throughout } from "../../harness/recovery-session";

type LiveConfig = LabObject & { metadata: { uid: string }; data: { value: string } };
const manifests = (files: PlanInputFile[], extra: { kustomizeEntry?: string } = {}): PlanIntent => ({ source: "manifests", files, ...extra });

// Issue #882: local manifests and Kustomize through one reviewed Plan.
describe("Manifest Plans", function () {
	this.timeout(300_000);
	const namespace = "e2e-plan-files";
	const closed = "e2e-plan-closed";
	let lab: Lab;
	let admin: ReturnType<typeof planDriver>;
	let restricted: ReturnType<typeof planDriver>;
	before(async () => {
		lab = await openLab("nodes");
		admin = planDriver(lab.client, lab.admin);
		restricted = planDriver(lab.client, lab.restricted);
		await lab.create([namespaceObject(namespace), namespaceObject(closed)]);
	});
	after(() => lab?.close());

	const config = (name: string, value = "one", place = namespace) => configObject({ name, namespace: place }, value);
	const file = (path: string, ...objects: LabObject[]) => manifestFile(path, objects, lab.owner);
	const live = (name: string) => lab.get<LiveConfig>("configmap", name, namespace);
	const names = async (prefix: string) => (await lab.list<LiveConfig>("configmaps", namespace)).map(({ metadata }) => metadata.name).filter((name) => name.startsWith(prefix)).sort();

	it("previews a directory without writing, then reports every object", async () => {
		const files = [
			file("app/web.yaml", workloadObject({ name: "dir-web", namespace })),
			file("app/settings/config.yaml", config("dir-one"), config("dir-two")),
		];
		const reviewed = await admin.preview(manifests(files));
		expect(reviewed.items.map(({ review }) => review)).toEqual(["ready", "ready", "ready"]);
		// Configuration goes before the workload that reads it, whatever the file order is.
		expect(reviewed.items.map(({ target }) => target.name)).toEqual(["dir-one", "dir-two", "dir-web"]);
		expect(itemFor(reviewed, "dir-one").origin?.path).toBe("app/settings/config.yaml");
		expect(itemFor(reviewed, "dir-two").origin?.line).toBeGreaterThan(1);
		expect(await names("dir-")).toEqual([]);

		const run = await admin.run(reviewed);
		expect(run.state).toBe("completed");
		expect(run.items.map(({ state }) => state)).toEqual(["applied", "applied", "applied"]);
		expect(outcomeFor(run, itemFor(reviewed, "dir-one")).uid).toBe((await live("dir-one")).metadata.uid);
		await lab.get("deployment", "dir-web", namespace);

		// A second review of the same files finds nothing left to do.
		const again = await admin.preview(manifests(files));
		expect(again.items.map(({ review }) => review)).toEqual(["unchanged", "unchanged", "unchanged"]);
		expect(again.reviewId).toBeUndefined();
	});

	it("renders an overlay as kubectl does and applies the result", async () => {
		const text = (path: string, content: JsonObject) => ({ path, content: stringify(content) });
		const files = [
			file("base/web.yaml", workloadObject({ name: "web", namespace })),
			file("base/config.yaml", config("config")),
			text("base/kustomization.yaml", { resources: ["web.yaml", "config.yaml"] }),
			text("overlays/lab/kustomization.yaml", { resources: ["../../base"], namePrefix: "kus-", patches: [{ path: "replicas.yaml" }] }),
			text("overlays/lab/replicas.yaml", { apiVersion: "apps/v1", kind: "Deployment", metadata: { name: "web", namespace }, spec: { replicas: 2 } }),
		];
		const root = await mkdtemp(join(tmpdir(), "kubecove-kustomize-"));
		try {
			for (const { path, content } of files) {
				await mkdir(dirname(join(root, path)), { recursive: true });
				await writeFile(join(root, path), content);
			}
			const rendered = await lab.kubectl(["kustomize", join(root, "overlays/lab"), "-o", join(root, "rendered.yaml")]).then(() => lab.kubectl(["create", "--dry-run=client", "-f", join(root, "rendered.yaml"), "-o", "name"]));
			const reviewed = await admin.preview(manifests(files, { kustomizeEntry: "overlays/lab" }));
			const identities = reviewed.items.map(({ target }) => target.kind === "Deployment" ? `deployment.apps/${target.name}` : `${target.kind.toLowerCase()}/${target.name}`);
			expect(identities.sort()).toEqual(rendered.split("\n").sort());
			expect((await admin.run(reviewed)).state).toBe("completed");
			expect((await lab.get<{ spec: { replicas: number } }>("deployment", "kus-web", namespace)).spec.replicas).toBe(2);
		} finally { await rm(root, { recursive: true, force: true }); }
	});

	it("does not fetch a remote base", async () => {
		const remote = { path: "kustomization.yaml", content: stringify({ resources: ["https://example.invalid/base.yaml"] }) };
		expect(await notConfirmable(admin.preview(manifests([remote], { kustomizeEntry: "" })))).toMatch(/remote|local|https/i);
	});

	it("binds a review to the file bytes it read", async () => {
		const first = await admin.preview(manifests([file("a.yaml", config("bytes", "one"))]));
		const same = await admin.preview(manifests([file("a.yaml", config("bytes", "one"))]));
		const second = await admin.preview(manifests([file("a.yaml", config("bytes", "two"))]));
		expect(same.inputDigest).toBe(first.inputDigest);
		expect(second.inputDigest).not.toBe(first.inputDigest);
		await refusal(admin.start(first));
		expect(await names("bytes")).toEqual([]);
		expect((await admin.run(second)).state).toBe("completed");
		expect((await live("bytes")).data.value).toBe("two");
	});

	it("leaves an object alone that changed after the review", async () => {
		// Created by a Plan, so that KubeCove may change them.
		expect((await admin.run(await admin.preview(manifests([file("a.yaml", config("moved"), config("moved-too"))])))).state).toBe("completed");
		const reviewed = await admin.preview(manifests([file("a.yaml", config("moved", "from-plan"), config("moved-too", "from-plan"))]), "continue");
		await lab.merge("configmap", "moved", namespace, { data: { value: "from-someone-else" } });
		const run = await admin.run(reviewed);
		expect(run.state).toBe("partial");
		expect(outcomeFor(run, itemFor(reviewed, "moved")).state).toBe("failed");
		expect(outcomeFor(run, itemFor(reviewed, "moved-too")).state).toBe("applied");
		expect((await live("moved")).data.value).toBe("from-someone-else");
		expect((await live("moved-too")).data.value).toBe("from-plan");
	});

	it("changes what a Plan created, again and again", async () => {
		const states: string[] = [];
		for (const value of ["one", "two", "three"]) {
			const reviewed = await admin.preview(manifests([file("a.yaml", config("again", value))]));
			states.push(`${itemFor(reviewed, "again").operation} ${(await admin.run(reviewed)).state}`);
			expect((await live("again")).data.value).toBe(value);
		}
		expect(states).toEqual(["create completed", "apply completed", "apply completed"]);
	});

	it("never takes a field that kubectl owns", async () => {
		await lab.create([config("theirs")]);
		const reviewed = await admin.preview(manifests([file("a.yaml", config("theirs", "from-plan"))]));
		const item = itemFor(reviewed, "theirs");
		expect(item.review).toBe("blocked");
		expect(item.reason).toContain("kubectl-create");
		expect(reviewed.reviewId).toBeUndefined();
		expect((await live("theirs")).data.value).toBe("one");
	});

	it("refuses one object that two files describe", async () => {
		const files = [file("a.yaml", config("twice", "one")), file("b.yaml", config("twice", "two"))];
		expect(await notConfirmable(admin.preview(manifests(files)))).toMatch(/twice|duplicate|same object|more than once/i);
		expect(await names("twice")).toEqual([]);
	});

	it("shows a denied object beside an allowed one and confirms neither", async () => {
		await grant(lab, "plan-files-writer", namespace, { group: "", resource: "configmaps", verbs: ["create", "patch"] });
		const reviewed = await restricted.preview(manifests([file("a.yaml", config("allowed"), config("denied", "one", closed))]));
		expect(itemFor(reviewed, "allowed").review).toBe("ready");
		const denied = itemFor(reviewed, "denied");
		expect(denied.review).toBe("denied");
		expect(denied.reason).toBeTruthy();
		expect(reviewed.reviewId).toBeUndefined();
		expect(await names("allowed")).toEqual([]);
	});

	it("writes nothing after the permission was removed", async () => {
		const revoke = await grant(lab, "plan-files-temporary", closed, { group: "", resource: "configmaps", verbs: ["create", "patch"] });
		const reviewed = await restricted.preview(manifests([file("a.yaml", config("revoked", "one", closed))]));
		await revoke();
		const run = await restricted.run(reviewed);
		expect(run.items.map(({ state }) => state)).toEqual(["failed"]);
		expect(await lab.kubectl(["get", "configmap", "revoked", "-n", closed, "--ignore-not-found", "-o", "name"])).toBe("");
	});

	/** Enough writes that a stop or a lost session lands in the middle. */
	const many = (prefix: string) => manifests([file("many.yaml", ...Array.from({ length: 40 }, (_, index) => config(`${prefix}-${String(index).padStart(2, "0")}`)))]);

	/** A new review has to find what the interrupted run left, and must not write those objects again. */
	async function reconcile(prefix: string, written: string[]) {
		expect(written.length).toBeLessThan(40);
		const before = new Map(await Promise.all(written.map(async (name) => [name, (await live(name)).metadata.uid] as const)));
		const reviewed: PlanPreview = await admin.preview(many(prefix));
		expect(reviewed.items.filter(({ review }) => review === "unchanged").map(({ target }) => target.name).sort()).toEqual(written);
		expect(reviewed.items.filter(({ review }) => review === "ready")).toHaveLength(40 - written.length);
		expect((await admin.run(reviewed)).state).toBe("completed");
		expect(await names(prefix)).toHaveLength(40);
		for (const [name, uid] of before) expect((await live(name)).metadata.uid).toBe(uid);
	}

	it("stops between two objects and reconciles before the retry", async () => {
		const reviewed = await admin.preview(many("stop"));
		const started = await admin.start(reviewed);
		await stopPlanRun(lab.client, { runId: started.runId });
		const run = await admin.ended(started, reviewed);
		expect(run.state).toBe("stopped");
		const written = run.items.filter(({ state }) => state === "applied").map(({ target }) => target.name).sort();
		expect(run.items.filter(({ state }) => state === "notStarted")).toHaveLength(40 - written.length);
		expect(await names("stop")).toEqual(written);
		await refusal(admin.start(reviewed));
		await reconcile("stop", written);
	});

	it("starts nothing more after its session ended, and a new session reconciles", async () => {
		const other = await lab.openSession();
		const theirs = planDriver(other.client, lab.admin);
		await theirs.start(await theirs.preview(many("lost")));
		await other.end();
		let previous = -1;
		const written = await eventually("the item in flight to finish", async () => {
			const found = await names("lost");
			const still = found.length === previous;
			previous = found.length;
			return still ? found : undefined;
		}, 20_000, 2_000);
		await throughout(5_000, async () => { expect(await names("lost")).toEqual(written); });
		await reconcile("lost", written);
	});

	it("starts one run when the answer to the confirmation is lost", async () => {
		const known = (await listPlanRuns(lab.client)).map(({ runId }) => runId);
		const { reviewed, seen } = await lab.loseAnswer("start_plan", "afterResponse", () => admin.preview(manifests([file("a.yaml", config("answer"))])), (review, client) => admin.start(review, client));
		expect(seen.sent).toBe(1);
		const fresh = (await listPlanRuns(lab.client)).filter(({ runId }) => !known.includes(runId));
		expect(fresh).toHaveLength(1);
		expect((await admin.ended(fresh[0], reviewed)).state).toBe("completed");
		await refusal(startPlan(lab.client, { reviewId: reviewed.reviewId ?? "" }));
		expect(await names("answer")).toEqual(["answer"]);
	});
});
