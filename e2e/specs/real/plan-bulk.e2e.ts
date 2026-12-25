import { expect } from "@wdio/globals";
import { after, before, describe, it } from "mocha";
import type { PlanSelectedObject } from "../../../src/lib/plans-types";
import type { LabObject } from "../../harness/lab-owner";
import { grant, podObject, workloadObject } from "../../harness/nodes-fixtures";
import { itemFor, outcomeFor } from "../../harness/plan-proof";
import { planDriver } from "../../harness/plan-session";
import { namespaceObject } from "../../harness/recovery-fixtures";
import { eventually, type Lab, openLab, throughout } from "../../harness/recovery-session";

type Live = LabObject & { metadata: { uid: string; generation?: number }; status?: { phase?: string; reason?: string } };

// Issue #882: one vetted action on several selected objects.
describe("Bulk Plans", function () {
	this.timeout(360_000);
	const namespace = "e2e-plan-bulk";
	const closed = "e2e-plan-bulk-closed";
	const evicted = ["evicted-a", "evicted-b", "evicted-c", "evicted-d"];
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

	const live = (kind: string, name: string, place = namespace) => lab.get<Live>(kind, name, place);
	async function select(kind: "pod" | "deployment", name: string, place = namespace): Promise<PlanSelectedObject> {
		const { apiVersion, kind: liveKind, metadata } = await live(kind, name, place);
		return { apiVersion, kind: liveKind, namespace: place, name, uid: metadata.uid };
	}

	describe("on evicted Pods", () => {
		before(async () => {
			// The kubelet evicts these for real, because they write more than their volume allows.
			const overflow = ["sh", "-c", "dd if=/dev/zero of=/data/fill bs=1M count=8; sleep 86400"];
			await lab.create([podObject({ name: "healthy", namespace }), ...evicted.map((name) => podObject({ name, namespace, command: overflow, data: { sizeLimit: "1Mi" } }))]);
			for (const name of evicted) await eventually(`${name} to be evicted`, async () => {
				const { status } = await live("pod", name);
				return status?.phase === "Failed" && status.reason === "Evicted" || undefined;
			}, 240_000);
			await lab.kubectl(["wait", "--for=condition=Ready", "pod/healthy", "-n", namespace, "--timeout=60s"]);
		});
		const podNames = async () => (await lab.list<Live>("pods", namespace)).map(({ metadata }) => metadata.name);

		it("deletes the selected Pods and no other", async () => {
			const healthy = (await live("pod", "healthy")).metadata.uid;
			const reviewed = await admin.preview({ source: "bulkAction", action: "delete", targets: [await select("pod", "evicted-a"), await select("pod", "evicted-b")] });
			expect(reviewed.items.map(({ operation, review }) => [operation, review])).toEqual([["delete", "ready"], ["delete", "ready"]]);
			expect(await podNames()).toEqual(expect.arrayContaining(evicted));
			expect((await admin.run(reviewed)).state).toBe("completed");
			await eventually("the two Pods to be gone", async () => !(await podNames()).some((name) => name === "evicted-a" || name === "evicted-b") || undefined);
			expect((await podNames()).sort()).toEqual(["evicted-c", "evicted-d", "healthy"]);
			expect((await live("pod", "healthy")).metadata.uid).toBe(healthy);
		});

		it("keeps a Pod that took over a selected name", async () => {
			const reviewed = await admin.preview({ source: "bulkAction", action: "delete", targets: [await select("pod", "evicted-c"), await select("pod", "evicted-d")] }, "continue");
			await lab.remove({ kind: "pod", name: "evicted-c", namespace });
			await lab.create([podObject({ name: "evicted-c", namespace })]);
			const replacement = (await live("pod", "evicted-c")).metadata.uid;
			const run = await admin.run(reviewed);
			expect(run.state).toBe("partial");
			expect(outcomeFor(run, itemFor(reviewed, "evicted-c")).state).toBe("failed");
			expect(outcomeFor(run, itemFor(reviewed, "evicted-d")).state).toBe("applied");
			await throughout(3_000, async () => { expect((await live("pod", "evicted-c")).metadata.uid).toBe(replacement); });
		});
	});

	describe("as a restart", () => {
		const restarts = [["web-one", namespace], ["web-two", namespace], ["web-closed", closed]] as const;
		before(async () => {
			await lab.create(restarts.map(([name, place]) => workloadObject({ name, namespace: place })));
			for (const [name, place] of restarts) await lab.kubectl(["rollout", "status", `deployment/${name}`, "-n", place, "--timeout=120s"]);
		});
		const targets = () => Promise.all(restarts.map(([name, place]) => select("deployment", name, place)));
		const generations = () => Promise.all(restarts.map(async ([name, place]) => (await live("deployment", name, place)).metadata.generation));

		it("restarts what is allowed and names the denied one as not sent", async () => {
			await grant(lab, "bulk-restarter", namespace, { group: "apps", resource: "deployments", verbs: ["patch"] });
			const before = await generations();
			const pods = (await Promise.all(["web-one", "web-two"].map((name) => lab.workload(name, namespace)))).map((workload) => workload.pods.map(({ metadata }) => metadata.uid));
			const reviewed = await restricted.preview({ source: "bulkAction", action: "restart", targets: await targets() }, "continue");
			expect(["web-one", "web-two", "web-closed"].map((name) => itemFor(reviewed, name).review)).toEqual(["ready", "ready", "denied"]);
			expect(itemFor(reviewed, "web-closed").reason).toBeTruthy();
			expect(await generations()).toEqual(before);

			const run = await restricted.run(reviewed);
			expect(["web-one", "web-two"].map((name) => outcomeFor(run, itemFor(reviewed, name)).state)).toEqual(["applied", "applied"]);
			expect(["failed", "notStarted", "excluded"]).toContain(outcomeFor(run, itemFor(reviewed, "web-closed")).state);
			expect((await generations())[2]).toBe(before[2]);
			for (const [index, name] of ["web-one", "web-two"].entries()) {
				await eventually(`${name} to run new Pods`, async () => (await lab.workload(name, namespace)).ready(pods[index]) || undefined, 120_000);
			}
		});

		it("restarts nothing after the permission was removed", async () => {
			const revoke = await grant(lab, "bulk-temporary", closed, { group: "apps", resource: "deployments", verbs: ["patch"] });
			const reviewed = await restricted.preview({ source: "bulkAction", action: "restart", targets: [await select("deployment", "web-closed", closed)] });
			await revoke();
			const before = await generations();
			const run = await restricted.run(reviewed);
			expect(run.items.map(({ state }) => state)).toEqual(["failed"]);
			expect(await generations()).toEqual(before);
		});
	});
});
