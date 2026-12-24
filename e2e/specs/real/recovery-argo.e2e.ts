import { expect } from "@wdio/globals";
import { after, before, describe, it } from "mocha";
import type { RecoveryReport } from "../../../src/lib/recovery-types";
import { getDeliveryTrace } from "../../../src/lib/tauri-delivery";
import { getRecoveryReport } from "../../../src/lib/tauri-recovery";
import { temporaryGrant } from "../../harness/recovery-actions";
import { type ArgoDelivery, argoDelivery } from "../../harness/recovery-argo";
import { claimsSuccess, stageState } from "../../harness/recovery-proof";
import { eventually, type Lab, openLab, recoveryTarget, refusal, throughout } from "../../harness/recovery-session";

const settled = (verdict: RecoveryReport["verdict"]) => (report: RecoveryReport) => report.verdict === verdict;

// Issue #937, within ADR 0013: sync and retry through the Kubernetes transport.
describe("Argo CD recovery from a bad revision", function () {
	this.timeout(300_000);
	let lab: Lab;
	let app: ArgoDelivery;
	before(async () => {
		lab = await openLab();
		app = await argoDelivery(lab, { name: "lab-argo", namespace: "e2e-argo-recovery" });
	});
	after(() => lab?.close());

	it("traces the revision that Kubernetes refused, although the old Pods are healthy", async () => {
		const previous = (await app.read()).status?.operationState?.startedAt;
		const bad = await app.commit("rejected", "rejected");
		await app.syncElsewhere();
		expect((await app.ended(previous)).phase).toBe("Failed");
		expect((await lab.workload(app.name, app.namespace)).ready([])).toBe(true);

		const live = await eventually("Argo CD to compare the new revision", async () => {
			const current = await app.read();
			return current.status?.sync?.revision === bad ? current : undefined;
		});
		const trace = await getDeliveryTrace(lab.client, lab.admin, { role: "controller", ...recoveryTarget(live) });
		const [controller] = trace.controllers;
		if (!controller) throw new Error("the trace has no controller");
		const revision = (role: string) => controller.revisions.find((candidate) => candidate.role === role)?.value;
		expect(trace.identity).toBe("verified");
		expect(trace.state).toBe("failed");
		expect(controller.blockers.map(({ kind }) => kind)).toContain("reconcile");
		expect(revision("attempted")).toBe(bad);
		expect(revision("applied")).toBe(app.first);
	});

	it("reports recovery after the fix only once new Pods are ready, from one sync", async () => {
		const operations = await app.finished();
		const fixed = await app.commit("ready", "fixed");
		const { request } = await app.operate("sync", [fixed]);
		// `observe` checks every claim of recovery against the Pods.
		const reports = await lab.observe(lab.admin, request, settled("recovered"));
		expect(reports.some(({ verdict }) => verdict === "inProgress")).toBe(true);
		expect((await app.read()).status?.operationState?.syncResult?.revision).toBe(fixed);
		expect(await app.finished()).toBe(operations + 1);
	});

	it("does not report recovery when the sync succeeds and its Pods crash", async () => {
		const crashing = await app.commit("crash", "crash");
		const { request } = await app.operate("sync", [crashing]);
		const reports = await lab.observe(lab.admin, request, settled("notRecovered"), { timeoutMs: 180_000 });
		expect((await app.read()).status?.operationState?.phase).toBe("Succeeded");
		expect(reports.filter(claimsSuccess)).toEqual([]);
		const last = reports.at(-1);
		if (!last) throw new Error("no recovery report");
		expect(stageState(last, "finished")).toBe("confirmed");
		expect(stageState(last, "workload")).toBe("failed");
	});

	it("retries the recorded sync once and recovers", async () => {
		const operations = await app.finished();
		const repaired = await app.commit("ready", "repaired");
		// The recorded sync names no revision, so it delivers the branch as it is now.
		const { request } = await app.operate("retry", [repaired]);
		await lab.observe(lab.admin, request, settled("recovered"));
		expect(await app.finished()).toBe(operations + 1);
	});
});

describe("Argo CD review guards", function () {
	this.timeout(300_000);
	let lab: Lab;
	let app: ArgoDelivery;
	before(async () => {
		lab = await openLab();
		app = await argoDelivery(lab, { name: "lab-argo-guards", namespace: "e2e-argo-guards" });
	});
	after(() => lab?.close());

	/** Runs `work` and proves that no operation was requested, started or finished because of it. */
	async function withoutOperation(work: () => Promise<void>) {
		const started = (await app.read()).status?.operationState?.startedAt;
		const operations = await app.finished();
		await work();
		await throughout(5_000, async () => {
			const live = await app.read();
			expect(live.operation).toBeUndefined();
			expect(live.status?.operationState?.startedAt).toBe(started);
		});
		expect(await app.finished()).toBe(operations);
	}

	it("refuses a review after the Application changed, and refuses to use it twice", async () => {
		await app.commit("ready", "unwanted");
		await withoutOperation(async () => {
			const review = await app.review("sync");
			await app.patch({ metadata: { annotations: { "kubecove.io/e2e-edit": "after-review" } } });
			expect(await refusal(app.run(review))).toMatch(/changed (?:since|before)/i);
			expect(await refusal(app.run(review))).toMatch(/already submitted/i);
		});
	});

	it("refuses a review after the permission was removed", async () => {
		const revoke = await temporaryGrant(lab, { name: "lab-argo-operator", namespace: "argocd", group: "argoproj.io", resource: "applications", resourceName: app.name, verb: "patch" });
		await withoutOperation(async () => {
			const review = await app.review("sync", { context: lab.restricted });
			await revoke();
			expect(await refusal(app.run(review))).toMatch(/not authorized|denied|forbidden/i);
		});
	});

	it("does not accept old health while the controller is offline", async () => {
		const start = await lab.stopController("statefulset/argocd-application-controller", "argocd", "app.kubernetes.io/name=argocd-application-controller");
		const delivered = await app.commit("ready", "offline");
		const { request } = await app.operate("sync", [delivered]);
		await throughout(15_000, async () => {
			const report = await getRecoveryReport(lab.client, lab.admin, request);
			expect(report.verdict).toBe("inProgress");
			expect(stageState(report, "acknowledged")).toBe("waiting");
		});
		// The status Argo CD wrote before it stopped still says Healthy.
		expect((await app.read()).status?.health?.status).toBe("Healthy");
		await start();
		await lab.observe(lab.admin, request, settled("recovered"), { timeoutMs: 180_000 });
	});

	it("refuses a review of an Application that was replaced", async () => {
		const review = await app.review("sync");
		const application = app.objects.find(({ kind }) => kind === "Application");
		if (!application) throw new Error("the fixture has no Application");
		await lab.remove({ kind: "application.v1alpha1.argoproj.io", name: app.name, namespace: app.applicationNamespace });
		await lab.create([application]);
		expect(await refusal(app.run(review))).toMatch(/changed (?:since|before)/i);
		await throughout(5_000, async () => {
			const live = await app.read();
			expect(live.operation).toBeUndefined();
			expect(live.status?.operationState).toBeUndefined();
		});
	});
});

describe("Argo CD sync with a lost answer", function () {
	this.timeout(300_000);
	let lab: Lab;
	let app: ArgoDelivery;
	before(async () => {
		lab = await openLab();
		app = await argoDelivery(lab, { name: "lab-argo-lost", namespace: "e2e-argo-lost" });
	});
	after(() => lab?.close());

	const reviewed = async (revision: string) => {
		const review = await app.review("sync");
		return { review, request: await app.baseline("sync", [revision]) };
	};

	it("submits once and finds the result by reading", async () => {
		const operations = await app.finished();
		const delivered = await app.commit("ready", "after-response");
		const { reviewed: { review, request }, seen } = await lab.loseAnswer("run_argo_operation", "afterResponse", () => reviewed(delivered), ({ review }, client) => app.run(review, client));
		expect(seen.sent).toBe(1);
		expect(await refusal(app.run(review))).toMatch(/already submitted/i);
		await lab.observe(lab.admin, request, settled("recovered"));
		expect(await app.finished()).toBe(operations + 1);
	});

	it("submits at most once when the connection breaks before the answer", async () => {
		const operations = await app.finished();
		const delivered = await app.commit("ready", "after-send");
		const { reviewed: { request }, seen } = await lab.loseAnswer("run_argo_operation", "afterSend", () => reviewed(delivered), ({ review }, client) => app.run(review, client));
		expect(seen.sent).toBe(1);
		await throughout(30_000, async () => { expect(await app.finished()).toBeLessThanOrEqual(operations + 1); });
		// Either outcome is allowed. Claiming the wrong one is not.
		if (await app.finished() === operations) expect(claimsSuccess(await getRecoveryReport(lab.client, lab.admin, request))).toBe(false);
		else await lab.observe(lab.admin, request, settled("recovered"));
	});
});
