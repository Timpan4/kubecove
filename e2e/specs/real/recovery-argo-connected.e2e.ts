import { expect } from "@wdio/globals";
import { after, before, describe, it } from "mocha";
import { claimsSuccess, stageState } from "../../harness/recovery-proof";
import { type ArgoDelivery, argoDelivery, connectLabArgo } from "../../harness/recovery-argo";
import { argoApplicationNamespace } from "../../harness/recovery-lab";
import { CommandFailure, type Lab, openLab, refusal, throughout } from "../../harness/recovery-session";

const failure = (operation: { phase: string; message?: string }) => `${operation.phase}: ${operation.message ?? ""}`;

// Issue #937, within ADR 0013: operations through the lab's own Argo CD server.
describe("connected Argo CD operations", function () {
	this.timeout(300_000);
	let lab: Lab;
	let app: ArgoDelivery;
	let connectionId: string;
	before(async () => {
		lab = await openLab();
		connectionId = await connectLabArgo(lab, "e2e-recovery-argo");
		app = await argoDelivery(lab, { name: "lab-connected", namespace: "e2e-argo-connected" });
	});
	after(() => lab?.close());

	it("keeps a terminate review from ending the operation that replaced the reviewed one", async () => {
		const before = (await app.read()).status?.operationState?.startedAt;
		await app.commit("hold", "hold");
		await app.syncElsewhere();
		const first = await app.running(before);
		const review = await app.review("terminate", { connectionId });

		// Another operator ends the reviewed operation and starts the next one.
		await app.patch({ status: { operationState: { phase: "Terminating" } } });
		await app.ended(before);
		await app.syncElsewhere();
		const second = await app.running(first.startedAt);

		expect(await refusal(app.run(review))).toMatch(/another Argo CD operation replaced/i);
		await throughout(8_000, async () => {
			const operation = (await app.read()).status?.operationState;
			expect([operation?.startedAt, operation?.phase]).toEqual([second.startedAt, "Running"]);
		});

		const { request } = await app.operate("terminate", [], { connectionId });
		const ended = await app.ended(first.startedAt);
		expect(ended.startedAt).toBe(second.startedAt);
		expect(ended.phase).toBe("Failed");
		const last = (await lab.observe(lab.admin, request, claimsSuccess)).at(-1);
		// Ending an operation restores no workload.
		expect(last?.verdict).toBe("completed");
		expect(last && stageState(last, "workload")).toBe("notApplicable");
	});

	it("refuses a resource action that Argo CD no longer offers", async () => {
		const restored = await app.commit("ready", "restored");
		const { request } = await app.operate("sync", [restored], { connectionId });
		await lab.observe(lab.admin, request, ({ verdict }) => verdict === "recovered");
		const review = await app.review("resourceAction", { connectionId }, {
			resourceAction: "pause", resources: [{ group: "apps", version: "v1", kind: "Deployment", namespace: app.namespace, name: app.name }],
		});
		await lab.merge("deployment", app.name, app.namespace, { spec: { paused: true } });
		const { metadata: { generation } } = (await lab.workload(app.name, app.namespace)).deployment;
		expect(await refusal(app.run(review))).toMatch(/not reported|disabled by Argo CD/i);
		await throughout(3_000, async () => { expect((await lab.workload(app.name, app.namespace)).deployment.metadata.generation).toBe(generation); });
		await lab.merge("deployment", app.name, app.namespace, { spec: { paused: false } });
	});

	it("shows Argo CD's refusal to roll back while automated sync is on", async () => {
		const history = (await app.read()).status?.history ?? [];
		const [target] = history;
		if (!target || history.length < 2) throw new Error("the Application needs an earlier delivery to roll back to");
		await app.patch({ spec: { syncPolicy: { automated: {} } } });
		const operations = await app.finished();
		// A refusal at review is as good as Argo CD's own refusal.
		expect(await refusal(app.submit("rollback", { connectionId }, { historyId: target.id }))).toMatch(/auto-?\s?(?:mated )?sync/i);
		expect(await app.finished()).toBe(operations);
		expect((await app.read()).status?.history?.at(-1)?.id).toBe(history.at(-1)?.id);
	});
});

describe("Argo CD sync settings that KubeCove must keep", function () {
	this.timeout(300_000);
	let lab: Lab;
	let connectionId: string;
	before(async () => {
		lab = await openLab();
		connectionId = await connectLabArgo(lab, "e2e-recovery-settings");
	});
	after(() => lab?.close());

	it("keeps the Application's own sync options in a default sync, over both transports", async () => {
		const app = await argoDelivery(lab, { name: "lab-options", namespace: "e2e-argo-options", syncOptions: ["ServerSideApply=true"] });
		for (const transport of [{ connectionId }, {}]) {
			const previous = (await app.read()).status?.operationState?.startedAt;
			await app.submit("sync", transport);
			const operation = await app.ended(previous);
			expect(failure(operation)).toMatch(/^Succeeded/);
			expect(operation.operation.sync?.syncOptions).toEqual(["ServerSideApply=true"]);
		}
	});

	it("never shows a revision as reviewed that a multi-source sync ignores", async () => {
		const app = await argoDelivery(lab, { name: "lab-sources", namespace: "e2e-argo-sources", morePaths: ["extra"] });
		await app.commit("ready", "newer");
		const previous = (await app.read()).status?.operationState?.startedAt;
		let shown: string | null | undefined;
		try {
			shown = (await app.submit("sync", { connectionId }, { revision: app.first })).reviewed.reviewedRequest?.revision;
		} catch (error) {
			// Refusing the revision is correct too, as long as nothing started.
			if (!(error instanceof CommandFailure)) throw error;
			expect((await app.read()).status?.operationState?.startedAt).toBe(previous);
			return;
		}
		const { syncResult } = await app.ended(previous);
		// 84b604ae6 shows the revision in its review and Argo CD delivers the branch instead.
		if (shown) expect(syncResult?.revisions).toEqual([shown, shown]);
	});
});

describe("Argo CD Applications that share a name", function () {
	this.timeout(300_000);
	let lab: Lab;
	let connectionId: string;
	let namesake: ArgoDelivery;
	let app: ArgoDelivery;
	before(async () => {
		lab = await openLab();
		connectionId = await connectLabArgo(lab, "e2e-recovery-namesakes");
		namesake = await argoDelivery(lab, { name: "lab-namesake", namespace: "e2e-namesake-first" });
		app = await argoDelivery(lab, { name: "lab-namesake", namespace: "e2e-namesake-second", applicationNamespace: argoApplicationNamespace, project: "lab-namesake-second" });
	});
	after(() => lab?.close());

	/** What an operation on the wrong Application would change. */
	async function footprint(delivery: ArgoDelivery) {
		const { metadata: { uid }, operation, status } = await delivery.read();
		const { deployment, pods } = await lab.workload(delivery.name, delivery.namespace);
		return { uid, operation, startedAt: status?.operationState?.startedAt, history: status?.history?.length, finished: await delivery.finished(), generation: deployment.metadata.generation, pods: pods.map((pod) => pod.metadata.uid).sort() };
	}

	// 84b604ae6 names the namespace only in the query, which Argo CD's sync ignores, so it fails here.
	it("syncs only the reviewed Application, then retries only that one", async () => {
		// Both have something new to deliver, so a sync of the wrong one shows.
		await namesake.commit("ready", "namesake-newer");
		const newer = await app.commit("ready", "newer");
		const untouched = await footprint(namesake);

		for (const action of ["sync", "retry"] as const) {
			const previous = (await app.read()).status?.operationState?.startedAt;
			const operations = await app.finished();
			const { reviewed } = await app.submit(action, { connectionId });
			expect(reviewed.reviewedRequest?.application.namespace).toBe(argoApplicationNamespace);
			const operation = await app.ended(previous, 60_000);
			expect(failure(operation)).toMatch(/^Succeeded/);
			expect(operation.syncResult?.revision).toBe(newer);
			expect(await app.finished()).toBe(operations + 1);
			expect(await footprint(namesake)).toEqual(untouched);
		}
	});
});
