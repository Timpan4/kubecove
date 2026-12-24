import { expect } from "@wdio/globals";
import { after, before, describe, it } from "mocha";
import type { RecoveryReport } from "../../../src/lib/recovery-types";
import { getRecoveryReport } from "../../../src/lib/tauri-recovery";
import { fluxNamespace } from "../../harness/flux";
import type { LabObject } from "../../harness/lab-owner";
import { temporaryGrant } from "../../harness/recovery-actions";
import { type FluxDelivery, fluxDelivery, isFluxReady, requestedAt } from "../../harness/recovery-flux";
import { claimsSuccess, fluxReconciliations, stageState } from "../../harness/recovery-proof";
import { eventually, type Lab, openLab, refusal, resourceArgument, throughout } from "../../harness/recovery-session";

const settled = (verdict: RecoveryReport["verdict"]) => (report: RecoveryReport) => report.verdict === verdict;

// Issue #938, within ADR 0039.
describe("Flux operations", function () {
	this.timeout(300_000);
	let lab: Lab;
	let app: FluxDelivery;
	before(async () => {
		lab = await openLab();
		app = await fluxDelivery(lab, { name: "lab-flux", namespace: "e2e-flux-recovery" });
	});
	after(() => lab?.close());

	/** Drift that only a reconcile repairs. Flux keeps saying Ready=True. */
	async function removePods() {
		await lab.kubectl(["scale", `deployment/${app.name}`, "-n", app.namespace, "--replicas=0"]);
		await eventually("the Pods to be gone", async () => (await lab.workload(app.name, app.namespace)).pods.length === 0 || undefined);
		expect(isFluxReady(await app.read())).toBe("True");
	}
	const stopFlux = () => lab.stopController("deployment/kustomize-controller", fluxNamespace, "app=kustomize-controller");

	it("fetches a source once and says that this delivers nothing by itself", async () => {
		const { request, preview } = await app.operate("reconcile", app.source);
		const last = (await lab.observe(lab.admin, request, claimsSuccess)).at(-1);
		expect(last?.verdict).toBe("completed");
		expect((await app.read(app.source)).status?.lastHandledReconcileAt).toBe(preview.observation.requestToken);
	});

	it("restores removed Pods with one acknowledged reconcile", async () => {
		await removePods();
		const count = fluxReconciliations((await app.read()).status);
		const { request, preview } = await app.operate("reconcile");
		expect(request.requestToken).toBeTruthy();
		await lab.observe(lab.admin, request, settled("recovered"));
		const { status } = await app.read();
		expect(status?.lastHandledReconcileAt).toBe(preview.observation.requestToken);
		expect(fluxReconciliations(status)).toBe(count + 1);
	});

	it("does not accept an old Ready while the controller is offline, and reports a superseded request", async () => {
		await removePods();
		const start = await stopFlux();
		const first = await app.operate("reconcile");
		await throughout(12_000, async () => {
			const report = await getRecoveryReport(lab.client, lab.admin, first.request);
			expect(isFluxReady(await app.read())).toBe("True");
			expect(report.verdict).toBe("inProgress");
			expect(stageState(report, "acknowledged")).toBe("waiting");
		});

		const second = await app.operate("reconcile");
		expect(second.request.requestToken).not.toBe(first.request.requestToken);
		await start();
		await lab.observe(lab.admin, second.request, settled("recovered"), { timeoutMs: 180_000 });
		const replaced = (await lab.observe(lab.admin, first.request, settled("superseded"))).filter(claimsSuccess);
		expect(replaced).toEqual([]);
	});

	it("holds a commit while suspended and delivers it on resume", async () => {
		const suspended = await app.operate("suspend");
		expect((await lab.observe(lab.admin, suspended.request, claimsSuccess)).at(-1)?.verdict).toBe("completed");
		const held = await app.commit("ready", "held");
		await app.fetchElsewhere(held);
		await throughout(5_000, async () => { expect((await app.read()).status?.lastAppliedRevision).not.toBe(app.revisionOf(held)); });
		// Flux ignores a reconcile request on a suspended object.
		await refusal(app.review("reconcile"));

		const resumed = await app.operate("resume");
		expect(resumed.preview.queuedChange?.state).toBe("waiting");
		expect(resumed.request.intendedRevisions).toEqual([app.revisionOf(held)]);
		await lab.observe(lab.admin, resumed.request, settled("recovered"));
		expect((await app.read()).status?.lastAppliedRevision).toBe(app.revisionOf(held));
	});

	it("does not report recovery when the resumed revision crashes", async () => {
		await app.operate("suspend");
		const crashing = await app.commit("crash", "crash");
		await app.fetchElsewhere(crashing);
		const { request } = await app.operate("resume");
		const reports = await lab.observe(lab.admin, request, settled("notRecovered"), { timeoutMs: 180_000 });
		expect(reports.filter(claimsSuccess)).toEqual([]);

		const repaired = await app.commit("ready", "repaired");
		await app.fetchElsewhere(repaired);
		await eventually("the repaired revision", async () => {
			const live = await app.read();
			return live.status?.lastAppliedRevision === app.revisionOf(repaired) && isFluxReady(live) === "True" || undefined;
		}, 180_000);
	});

	it("submits once when the answer is lost", async () => {
		await removePods();
		const count = fluxReconciliations((await app.read()).status);
		const submittedAt = new Date().toISOString();
		const { reviewed, seen } = await lab.loseAnswer("execute_flux_operation", "afterResponse", () => app.reviewed("reconcile"), ({ preview }, client) => app.execute(preview, client));
		expect(seen.sent).toBe(1);
		await refusal(app.execute(reviewed.preview));
		await lab.observe(lab.admin, app.requestFor(reviewed, submittedAt), settled("recovered"));
		const { status } = await app.read();
		expect(status?.lastHandledReconcileAt).toBe(reviewed.preview.observation.requestToken);
		expect(fluxReconciliations(status)).toBe(count + 1);
	});

	it("submits at most once when the connection breaks before the answer", async () => {
		const count = fluxReconciliations((await app.read()).status);
		const { seen } = await lab.loseAnswer("execute_flux_operation", "afterSend", () => app.reviewed("reconcile"), ({ preview }, client) => app.execute(preview, client));
		expect(seen.sent).toBe(1);
		await throughout(15_000, async () => { expect(fluxReconciliations((await app.read()).status)).toBeLessThanOrEqual(count + 1); });
	});

	/** Proves that `work` left the request annotation and the spec alone. */
	async function withoutWrite(work: () => Promise<void>) {
		const written = async () => { const { metadata, spec } = await app.read(); return [metadata.annotations?.[requestedAt], spec.suspend]; };
		const previous = await written();
		await work();
		await throughout(5_000, async () => { expect(await written()).toEqual(previous); });
	}

	it("refuses a review after the object changed, and refuses to use it twice", async () => {
		await withoutWrite(async () => {
			const review = await app.review("suspend");
			await app.patch({ metadata: { annotations: { "kubecove.io/e2e-edit": "after-review" } } });
			expect(await refusal(app.execute(review))).toMatch(/changed since the review/i);
			await refusal(app.execute(review));
		});
	});

	it("refuses a review after the permission was removed", async () => {
		const revoke = await temporaryGrant(lab, { name: "lab-flux-operator", namespace: fluxNamespace, group: "kustomize.toolkit.fluxcd.io", resource: "kustomizations", resourceName: app.name, verb: "patch" });
		await withoutWrite(async () => {
			const review = await app.review("suspend", lab.restricted);
			await revoke();
			expect(await refusal(app.execute(review))).toMatch(/denied|verify permission/i);
		});
	});

	it("refuses a review of an object that was replaced", async () => {
		const review = await app.review("suspend");
		await lab.remove({ kind: resourceArgument(app.applier), name: app.applier.metadata.name, namespace: fluxNamespace });
		await lab.create([app.applier]);
		expect(await refusal(app.execute(review))).toMatch(/replaced|changed since the review/i);
		await throughout(5_000, async () => { expect((await app.read()).spec.suspend ?? false).toBe(false); });
	});
});

describe("Flux operations on a HelmRelease", function () {
	this.timeout(300_000);
	let lab: Lab;
	let app: FluxDelivery;
	before(async () => {
		lab = await openLab();
		app = await fluxDelivery(lab, { name: "lab-flux-helm", namespace: "e2e-flux-helm", helm: true });
	});
	after(() => lab?.close());

	const release = async () => (await app.read()).status?.history?.[0]?.version;

	it("holds a chart while suspended and upgrades to it once on resume", async () => {
		const installed = await release();
		if (installed === undefined) throw new Error("Flux reports no Helm release");
		const suspended = await app.operate("suspend");
		expect((await lab.observe(lab.admin, suspended.request, claimsSuccess)).at(-1)?.verdict).toBe("completed");
		const held = await app.commit("ready", "held");
		await app.fetchElsewhere(held);
		await eventually("Flux to package the held chart", async () => {
			const chart = await lab.get<LabObject & { status?: { artifact?: { revision: string } } }>("helmchart.v1.source.toolkit.fluxcd.io", `${fluxNamespace}-${app.name}`, fluxNamespace);
			return chart.status?.artifact?.revision.includes(held.slice(0, 12)) || undefined;
		});
		await throughout(5_000, async () => { expect(await release()).toBe(installed); });

		const resumed = await app.operate("resume");
		await lab.observe(lab.admin, resumed.request, settled("recovered"), { timeoutMs: 180_000 });
		expect(await release()).toBe(installed + 1);
	});
});
