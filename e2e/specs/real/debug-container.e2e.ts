import { expect } from "@wdio/globals";
import { after, before, describe, it } from "mocha";
import type { DebugContainerObservation, DebugContainerRequest } from "../../../src/lib/debug-containers-types";
import { executeDebugContainer, getDebugContainerState, getDebugContainerStatus, previewDebugContainer, startDebugAttachSession } from "../../../src/lib/tauri-debug-containers";
import { createPodExecChannel, listPodExecSessions, stopPodExecSession, writePodExecStdin } from "../../../src/lib/tauri-streams";
import type { LabObject } from "../../harness/lab-owner";
import { admissionRule, busybox, distroless, grant, podObject } from "../../harness/nodes-fixtures";
import { namespaceObject } from "../../harness/recovery-fixtures";
import { eventually, type Lab, openLab, refusal, throughout } from "../../harness/recovery-session";

type LivePod = LabObject & {
	metadata: { uid: string };
	spec: { ephemeralContainers?: { name: string; image: string; targetContainerName?: string }[] };
	status?: { phase?: string };
};

// Issue #883 section 1, ADR 0048.
describe("Debug containers", function () {
	this.timeout(300_000);
	const namespace = "e2e-debug";
	const forbidden = "e2e-debug-forbidden";
	const policy = "e2e-no-debug";
	let lab: Lab;
	before(async () => {
		lab = await openLab("nodes");
		await lab.create([namespaceObject(namespace), namespaceObject(forbidden)]);
	});
	after(() => lab?.close());

	/** A Pod without any shell, which is when a user needs a debug container. */
	async function pod(name: string, place = namespace) {
		await lab.create([podObject({ name, namespace: place, image: distroless, command: null })]);
		await lab.kubectl(["wait", "--for=condition=Ready", `pod/${name}`, "-n", place, "--timeout=120s"]);
		return target(name, place);
	}
	const live = (name: string, place = namespace) => lab.get<LivePod>("pod", name, place);
	const target = async (name: string, place = namespace, clusterContext = lab.admin) => ({ clusterContext, namespace: place, podName: name, podUid: (await live(name, place)).metadata.uid });
	type Target = DebugContainerRequest["target"];
	const review = (podTarget: Target) => previewDebugContainer(lab.client, { target: podTarget, image: busybox, targetContainer: "app", shell: "sh", profile: "restricted" });
	const added = async ({ podName, namespace: place }: Target) => (await live(podName, place)).spec.ephemeralContainers ?? [];
	const observed = (podTarget: Target, container: string, done: (observation: DebugContainerObservation) => boolean) => eventually(`${container} to settle`, async () => {
		const observation = await getDebugContainerStatus(lab.client, { target: podTarget, container });
		return done(observation) ? observation : undefined;
	}, 120_000);
	const running = (podTarget: Target, container: string) => observed(podTarget, container, (observation) => observation.container?.phase === "running" && observation.container.attachable);

	it("previews without writing, adds one container and opens its shell", async () => {
		const web = await pod("web");
		const { available, targetContainers } = await getDebugContainerState(lab.client, { target: web });
		expect(available).toBe(true);
		expect(targetContainers.map(({ name }) => name)).toEqual(["app"]);
		const preview = await review(web);
		expect(preview.persistence).toBeTruthy();
		expect(await added(web)).toEqual([]);

		expect((await executeDebugContainer(lab.client, { reviewId: preview.reviewId })).submission).toBe("accepted");
		expect(await added(web)).toMatchObject([{ name: preview.container, image: busybox, targetContainerName: "app" }]);
		await running(web, preview.container);

		let output = "";
		const channel = createPodExecChannel((message) => { if (message.type === "output") output += message.data; }, lab.client);
		const session = await startDebugAttachSession(lab.client, { target: web, container: preview.container, terminalSize: { cols: 120, rows: 40 } }, channel);
		// The target's own process shows that both containers share one process namespace.
		await eventually("the shell to see the target process", async () => {
			await writePodExecStdin(lab.client, session.id, "echo mark-$((40+2)); cat /proc/[0-9]*/comm\n");
			return output.includes("mark-42") && /\bpause\b/.test(output) || undefined;
		}, 60_000, 2_000);
		await stopPodExecSession(lab.client, session.id);
		channel.close();
		// Detaching ends the session and leaves the container.
		await eventually("the session to end", async () => (await listPodExecSessions(lab.client)).every(({ id, status }) => id !== session.id || status === "exited") || undefined);
		expect((await getDebugContainerStatus(lab.client, { target: web, container: preview.container })).container?.phase).toBe("running");

		await refusal(executeDebugContainer(lab.client, { reviewId: preview.reviewId }));
		expect(await added(web)).toHaveLength(1);
	});

	it("ends the attached session with its backend session, not the container", async () => {
		const held = await pod("held");
		const preview = await review(held);
		await executeDebugContainer(lab.client, { reviewId: preview.reviewId });
		await running(held, preview.container);
		const other = await lab.openSession();
		await startDebugAttachSession(other.client, { target: held, container: preview.container, terminalSize: { cols: 80, rows: 24 } }, createPodExecChannel(() => {}, other.client));
		await other.end();
		await refusal(listPodExecSessions(other.client));
		await throughout(5_000, async () => { expect((await getDebugContainerStatus(lab.client, { target: held, container: preview.container })).container?.phase).toBe("running"); });
	});

	it("shows a denied account why and adds nothing", async () => {
		const denied = await pod("denied");
		const theirs = { ...denied, clusterContext: lab.restricted };
		const state = await getDebugContainerState(lab.client, { target: theirs });
		expect(state.available).toBe(false);
		expect(state.permissions.some(({ allowed, reason }) => !allowed && reason.length > 0)).toBe(true);
		expect(await refusal(review(theirs))).toMatch(/denied|forbidden|permission/i);
		expect(await added(denied)).toEqual([]);
	});

	it("adds nothing after the permission was removed", async () => {
		const revoked = await pod("revoked");
		// Attaching has its own permission, and the preview may ask for both.
		await grant(lab, "debug-attach", namespace, { group: "", resource: "pods/attach", verbs: ["create", "get"] });
		const revoke = await grant(lab, "debug-patch", namespace, { group: "", resource: "pods/ephemeralcontainers", verbs: ["patch"] });
		const preview = await review({ ...revoked, clusterContext: lab.restricted });
		await revoke();
		expect(await refusal(executeDebugContainer(lab.client, { reviewId: preview.reviewId }))).toMatch(/denied|forbidden|permission/i);
		await throughout(3_000, async () => { expect(await added(revoked)).toEqual([]); });
	});

	it("reports what admission refuses, before and after the review", async () => {
		const guarded = await pod("guarded", forbidden);
		const preview = await review(guarded);
		await lab.create(admissionRule(policy, forbidden, { resource: "pods/ephemeralcontainers", operation: "UPDATE", message: "the lab forbids debug containers here" }));
		// Ask the API server itself, so the case does not depend on KubeCove to know when the rule applies.
		await eventually("the admission rule to apply", async () => {
			const current = await live("guarded", forbidden);
			const attempt = { ...current, spec: { ...current.spec, ephemeralContainers: [{ name: "probe", image: busybox, command: ["true"] }] } };
			const path = `/api/v1/namespaces/${forbidden}/pods/guarded/ephemeralcontainers?dryRun=All`;
			try { await lab.kubectl(["replace", "--raw", path, "-f", "-"], JSON.stringify(attempt)); } catch (error) { return String(error).includes("the lab forbids") || undefined; }
			return undefined;
		}, 60_000);
		expect(await refusal(executeDebugContainer(lab.client, { reviewId: preview.reviewId }))).toMatch(/admission|forbids|denied/i);
		expect(await refusal(review(guarded))).toMatch(/the lab forbids debug containers here|admission/i);
		expect(await added(guarded)).toEqual([]);
	});

	it("refuses a Pod that took over the reviewed name", async () => {
		const old = await pod("replaced");
		const preview = await review(old);
		await lab.remove({ kind: "pod", name: "replaced", namespace });
		const current = await pod("replaced");
		await refusal(executeDebugContainer(lab.client, { reviewId: preview.reviewId }));
		await refusal(review(old));
		expect((await getDebugContainerStatus(lab.client, { target: old, container: preview.container })).pod).toBe("replaced");
		await throughout(3_000, async () => { expect(await added(current)).toEqual([]); });
	});

	it("adds one container when the answer is lost, and finds it by name", async () => {
		const lost = await pod("lost");
		const { reviewed, seen } = await lab.loseAnswer("execute_debug_container", "afterResponse", () => review(lost), ({ reviewId }, client) => executeDebugContainer(client, { reviewId }));
		expect(seen.sent).toBe(1);
		await refusal(executeDebugContainer(lab.client, { reviewId: reviewed.reviewId }));
		await running(lost, reviewed.container);
		expect((await added(lost)).map(({ name }) => name)).toEqual([reviewed.container]);
	});

	it("says that an image cannot be pulled instead of waiting quietly", async () => {
		const failing = await pod("failing");
		const image = `registry.invalid/none@sha256:${"0".repeat(64)}`;
		const preview = await previewDebugContainer(lab.client, { target: failing, image, shell: "sh", profile: "restricted" });
		await executeDebugContainer(lab.client, { reviewId: preview.reviewId });
		const { container } = await observed(failing, preview.container, (observation) => observation.container?.failing ?? false);
		expect(container?.reason).toMatch(/ImagePull|ErrImage/);
		expect(container?.attachable).toBe(false);
	});
});
