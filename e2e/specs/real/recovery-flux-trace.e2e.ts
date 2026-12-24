import { expect } from "@wdio/globals";
import { after, before, describe, it } from "mocha";
import { getDeliveryTrace } from "../../../src/lib/tauri-delivery";
import { type FluxDelivery, fluxDelivery, isFluxReady } from "../../harness/recovery-flux";
import { eventually, type Lab, openLab, recoveryTarget } from "../../harness/recovery-session";

describe("Flux delivery of a bad revision", function () {
	this.timeout(300_000);
	let lab: Lab;
	let app: FluxDelivery;
	before(async () => {
		lab = await openLab();
		app = await fluxDelivery(lab, { name: "lab-flux-trace", namespace: "e2e-flux-trace" });
	});
	after(() => lab?.close());

	const trace = async () => getDeliveryTrace(lab.client, lab.admin, { role: "controller", ...recoveryTarget(await app.read()) });

	it("traces the attempted and the applied revision, although the old Pods are healthy", async () => {
		expect((await trace()).state).toBe("delivered");

		const bad = await app.commit("rejected", "rejected");
		await app.fetchElsewhere(bad);
		await eventually("Flux to refuse the revision", async () => {
			const live = await app.read();
			return live.status?.lastAttemptedRevision === app.revisionOf(bad) && isFluxReady(live) === "False" || undefined;
		});
		expect((await lab.workload(app.name, app.namespace)).ready([])).toBe(true);

		const failed = await trace();
		const [controller] = failed.controllers;
		if (!controller) throw new Error("the trace has no controller");
		const revision = (role: string) => controller.revisions.find((candidate) => candidate.role === role)?.value;
		expect(failed.state).toBe("failed");
		expect(controller.blockers.map(({ kind }) => kind)).toContain("reconcile");
		expect(revision("available")).toBe(app.revisionOf(bad));
		expect(revision("attempted")).toBe(app.revisionOf(bad));
		expect(revision("applied")).toBe(app.revisionOf(app.first));
	});
});
