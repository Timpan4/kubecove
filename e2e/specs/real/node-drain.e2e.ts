import { expect } from "@wdio/globals";
import { after, afterEach, before, describe, it } from "mocha";
import type { NodeDrainOptions, PlanFailurePolicy, PlanPreview, PlanRun } from "../../../src/lib/plans-types";
import { getPlanRun, listPlanRuns, startPlan, stopPlanRun } from "../../../src/lib/tauri-plans";
import type { LabObject } from "../../harness/lab-owner";
import { budgetObject, podObject, statefulObject, workloadObject } from "../../harness/nodes-fixtures";
import { itemFor, outcomeFor } from "../../harness/plan-proof";
import { evictionCount, notConfirmable, planDriver } from "../../harness/plan-session";
import { namespaceObject } from "../../harness/recovery-fixtures";
import { eventually, type Lab, openLab, refusal, throughout } from "../../harness/recovery-session";

type LiveNode = LabObject & { metadata: { uid: string }; spec: { unschedulable?: boolean } };
type LivePod = LabObject & { metadata: { uid: string; ownerReferences?: { kind: string }[] }; spec: { nodeName?: string } };

// Issue #882: a drain is a cordon and then one eviction for each Pod.
describe("Node drain", function () {
	this.timeout(360_000);
	const namespace = "e2e-drain";
	let lab: Lab;
	let admin: ReturnType<typeof planDriver>;
	let node: LiveNode;
	let others: string[];
	before(async () => {
		lab = await openLab("nodes");
		admin = planDriver(lab.client, lab.admin);
		const workers: LiveNode[] = JSON.parse(await lab.kubectl(["get", "nodes", "-l", "!node-role.kubernetes.io/control-plane", "-o", "json"])).items;
		if (workers.length < 2) throw new Error("a drain needs a second worker for the replacements");
		node = workers[0];
		others = workers.slice(1).map(({ metadata }) => metadata.name);
	});
	// Each case drains the same Node, so nothing of the one before may be left on it.
	afterEach(async () => {
		await lab.kubectl(["uncordon", node.metadata.name]);
		await lab.remove({ kind: "namespace", name: namespace });
	});
	after(() => lab?.close());

	/** Leaves the scheduler one choice while `work` runs. Afterwards a drained Pod can go elsewhere. */
	async function onlyHere(work: () => Promise<void>) {
		await lab.kubectl(["cordon", ...others]);
		try { await work(); } finally { await lab.kubectl(["uncordon", ...others]); }
	}
	/** Puts the objects on the Node that the case drains, and waits until every Pod is ready there. */
	async function place(objects: LabObject[], pods: number) {
		await lab.create([namespaceObject(namespace)]);
		await onlyHere(async () => {
			await lab.create(objects);
			await eventually("the Pods to be scheduled", async () => (await podsHere()).length === pods || undefined);
		});
		await lab.kubectl(["wait", "--for=condition=Ready", "pod", "--all", "-n", namespace, "--timeout=120s"]);
		return podsHere();
	}
	const podsHere = async () => (await lab.list<LivePod>("pods", namespace)).filter(({ spec }) => spec.nodeName === node.metadata.name);
	const drain = (options: NodeDrainOptions = {}, onFailure: PlanFailurePolicy = "stop", driver = admin) => driver.preview({
		source: "nodeDrain", node: node.metadata.name, uid: node.metadata.uid,
		options: { ignoreDaemonSets: true, podTimeoutSeconds: 15, ...options },
	}, onFailure);
	const cordoned = async () => (await lab.get<LiveNode>("node", node.metadata.name)).spec.unschedulable ?? false;
	const evictable = ({ items }: PlanPreview) => items.filter(({ operation, review }) => operation === "evict" && review === "ready");
	const appliedEvictions = ({ items }: PlanRun) => items.filter(({ operation, state }) => operation === "evict" && state === "applied").length;
	/** A budget that already counts the Pod. A new one refuses for another reason. */
	async function protect(name: string) {
		await lab.create([budgetObject({ name, namespace })]);
		await eventually("the budget to count its Pods", async () => {
			const { status } = await lab.get<{ status?: { expectedPods?: number; currentHealthy?: number } }>("poddisruptionbudget", name, namespace);
			return status?.expectedPods === 1 && status.currentHealthy === 1 || undefined;
		});
	}
	const waitingOn = (runId: string, name: string, reviewed: PlanPreview) => eventually(`the drain to reach ${name}`, async () => outcomeFor(await getPlanRun(lab.client, { runId }), itemFor(reviewed, name)).state === "running" || undefined, 60_000, 250);

	it("shows every step first, then moves the Pods to another Node", async () => {
		const before = await place([workloadObject({ name: "web", replicas: 2, namespace })], 2);
		const count = await evictionCount(lab);
		const reviewed = await drain();
		expect(reviewed.items[0]).toMatchObject({ operation: "cordon", review: "ready", target: { kind: "Node", name: node.metadata.name } });
		expect(evictable(reviewed).map(({ target }) => target.name).sort()).toEqual(before.map(({ metadata }) => metadata.name).sort());
		const left = reviewed.items.filter(({ review }) => review === "excluded");
		expect(left.length).toBeGreaterThan(0);
		for (const { reason } of left) expect(reason).toMatch(/DaemonSet/);
		expect(await cordoned()).toBe(false);
		expect(await evictionCount(lab)).toBe(count);
		const uids = () => Promise.all(left.map(async ({ target }) => (await lab.get<LivePod>("pod", target.name, target.namespace)).metadata.uid));
		const kept = await uids();

		const run = await admin.run(reviewed);
		expect(run.state).toBe("completed");
		expect(await cordoned()).toBe(true);
		const previous = before.map(({ metadata }) => metadata.uid);
		await eventually("the replacements to be ready", async () => (await lab.workload("web", namespace)).ready(previous) || undefined);
		expect(await podsHere()).toEqual([]);
		expect(await evictionCount(lab)).toBe(count + 2);
		// The DaemonSet Pods that the preview promised to leave are the same ones.
		expect(await uids()).toEqual(kept);
	});

	it("names Pods that lose data or do not come back, and needs a choice for each", async () => {
		await place([podObject({ name: "bare", namespace }), workloadObject({ name: "cache", data: {}, namespace })], 2);
		const text = await notConfirmable(drain());
		expect(text).toMatch(/bare/);
		expect(text).toMatch(/emptyDir|local data/i);
		await notConfirmable(drain({ evictUnmanaged: true }));
		await notConfirmable(drain({ deleteEmptyDirData: true }));
		await notConfirmable(drain({ evictUnmanaged: true, deleteEmptyDirData: true, ignoreDaemonSets: false }));
		expect(evictable(await drain({ evictUnmanaged: true, deleteEmptyDirData: true }))).toHaveLength(2);
		expect(await cordoned()).toBe(false);
		expect(await podsHere()).toHaveLength(2);
	});

	it("names the budget that is in the way before the drain starts", async () => {
		await place([workloadObject({ name: "guarded", namespace })], 1);
		await protect("guarded");
		const reviewed = await drain();
		expect(JSON.stringify(reviewed)).toMatch(/PodDisruptionBudget|disruption budget/i);
		expect(await cordoned()).toBe(false);
	});

	/** Three single-Pod workloads. A budget appears after the review, so the refusal comes while the drain runs. */
	async function guardedDrain(onFailure: PlanFailurePolicy, podTimeoutSeconds: number) {
		await place(["first", "guarded", "last"].map((name) => workloadObject({ name, namespace })), 3);
		const reviewed = await drain({ podTimeoutSeconds }, onFailure);
		const queue = evictable(reviewed).map(({ target }) => target.name);
		// The Plan chooses the order. Guard the middle Pod, so there is one on each side.
		const guarded = queue[1];
		const name = ["first", "guarded", "last"].find((workload) => guarded.startsWith(`${workload}-`));
		if (queue.length !== 3 || !name) throw new Error(`unexpected evictions: ${queue.join(", ")}`);
		await protect(name);
		const uid = (await lab.get<LivePod>("pod", guarded, namespace)).metadata.uid;
		const count = await evictionCount(lab);
		return { reviewed, queue, guarded, name, uid, count };
	}
	const states = (run: PlanRun, reviewed: PlanPreview, queue: string[]) => queue.map((pod) => outcomeFor(run, itemFor(reviewed, pod)).state);

	it("keeps a Pod that its budget protects and reports a partial drain", async () => {
		const { reviewed, queue, guarded, uid, count } = await guardedDrain("continue", 5);
		const run = await admin.run(reviewed);
		expect(run.state).toBe("partial");
		expect(states(run, reviewed, queue)).toEqual(["applied", "failed", "applied"]);
		expect(outcomeFor(run, itemFor(reviewed, guarded)).message).toMatch(/budget/i);
		expect((await podsHere()).map(({ metadata }) => metadata.uid)).toEqual([uid]);
		expect(await evictionCount(lab)).toBe(count + 2);
		expect(await cordoned()).toBe(true);
	});

	it("starts nothing after the first refusal when asked to stop there", async () => {
		const { reviewed, queue, count } = await guardedDrain("stop", 5);
		const run = await admin.run(reviewed);
		expect(run.state).toBe("partial");
		expect(states(run, reviewed, queue)).toEqual(["applied", "failed", "notStarted"]);
		expect(await evictionCount(lab)).toBe(count + 1);
	});

	it("stops on request and evicts nothing afterwards", async () => {
		const { reviewed, queue, guarded, name, uid, count } = await guardedDrain("stop", 30);
		const { runId } = await admin.start(reviewed);
		await waitingOn(runId, guarded, reviewed);
		await stopPlanRun(lab.client, { runId });
		const run = await admin.ended({ runId }, reviewed);
		expect(run.state).toBe("stopped");
		const [first, refused, last] = states(run, reviewed, queue);
		expect([first, last]).toEqual(["applied", "notStarted"]);
		expect(refused).not.toBe("applied");
		// The way is free now. A drain that still ran would take it.
		await lab.remove({ kind: "poddisruptionbudget", name, namespace });
		await throughout(10_000, async () => { expect((await lab.get<LivePod>("pod", guarded, namespace)).metadata.uid).toBe(uid); });
		expect(await evictionCount(lab)).toBe(count + 1);
	});

	it("goes on through a reconnect and evicts every Pod once", async () => {
		const { reviewed, guarded, name, count } = await guardedDrain("stop", 120);
		const { runId } = await admin.start(reviewed);
		await waitingOn(runId, guarded, reviewed);
		await lab.disconnect();
		// The way opens while no client is connected.
		await lab.remove({ kind: "poddisruptionbudget", name, namespace });
		await lab.reconnect();
		expect((await listPlanRuns(lab.client))[0].runId).toBe(runId);
		await refusal(startPlan(lab.client, { reviewId: reviewed.reviewId ?? "" }));
		const run = await admin.ended({ runId }, reviewed);
		expect(run.state).toBe("completed");
		expect(appliedEvictions(run)).toBe(3);
		await throughout(10_000, async () => { expect(await evictionCount(lab)).toBe(count + 3); });
		for (const workload of ["first", "guarded", "last"]) await eventually(`${workload} to run elsewhere`, async () => (await lab.workload(workload, namespace)).ready([]) || undefined);
		expect(await podsHere()).toEqual([]);
	});

	it("evicts every Pod once when the answer to the confirmation is lost", async () => {
		await place([workloadObject({ name: "web", namespace })], 1);
		const count = await evictionCount(lab);
		const { reviewed, seen } = await lab.loseAnswer("start_plan", "afterResponse", () => drain(), (review, client) => admin.start(review, client));
		expect(seen.sent).toBe(1);
		const [latest] = await listPlanRuns(lab.client);
		expect((await admin.ended(latest, reviewed)).state).toBe("completed");
		await throughout(5_000, async () => { expect(await evictionCount(lab)).toBe(count + 1); });
	});

	it("does not evict a Pod that took over a reviewed name", async () => {
		await place([statefulObject({ name: "ledger", namespace })], 1);
		const reviewed = await drain({}, "continue");
		const old = itemFor(reviewed, "ledger-0").uid;
		await onlyHere(async () => {
			await lab.kubectl(["delete", "pod", "ledger-0", "-n", namespace, "--wait=true"]);
			await eventually("the replacement Pod", async () => (await podsHere()).some(({ metadata }) => metadata.uid !== old) || undefined);
		});
		const replacement = (await lab.get<LivePod>("pod", "ledger-0", namespace)).metadata.uid;
		await lab.kubectl(["wait", "--for=condition=Ready", "pod/ledger-0", "-n", namespace, "--timeout=60s"]);
		const run = await admin.run(reviewed);
		expect(outcomeFor(run, itemFor(reviewed, "ledger-0")).state).not.toBe("applied");
		expect((await lab.get<LivePod>("pod", "ledger-0", namespace)).metadata.uid).toBe(replacement);
	});

	it("refuses another Node under the reviewed name, and an account without the permission", async () => {
		await place([workloadObject({ name: "web", namespace })], 1);
		await notConfirmable(admin.preview({ source: "nodeDrain", node: node.metadata.name, uid: "00000000-0000-4000-8000-000000000000", options: { ignoreDaemonSets: true } }));
		await notConfirmable(drain({}, "stop", planDriver(lab.client, lab.restricted)));
		expect(await cordoned()).toBe(false);
		expect(await podsHere()).toHaveLength(1);
	});
});
