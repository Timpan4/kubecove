import { describe, expect, test } from "bun:test";
import type { DeliveryBlocker } from "@/lib/delivery-types";
import type { ProfileLinkState, ProfileTone, ResourceProfile } from "@/lib/profile-types";
import type { StorageDiagnosis, StorageFinding, StorageObject } from "@/lib/storage-diagnosis";
import { deliveryTraceMock } from "@/lib/tauri-dev-mock-delivery";
import { mockRolloutDiagnosis } from "@/lib/tauri-dev-mock-rollout";
import { type DetailsEvidence, rolloutStates, sectionOrder, sectionStating, unexplainedSignals } from "./details-composition";
import type { IncidentSignal } from "./helpers";
import type { ImagePullEvidence } from "./pod-image-pull-evidence";

const pull = (containerType: ImagePullEvidence["containerType"]): ImagePullEvidence =>
	({ containerType, container: "app", image: "web:2", reason: "ImagePullBackOff", message: "Back-off pulling web:2", previousState: undefined });
const object = (kind: string, name = "data"): StorageObject => ({ apiVersion: "v1", kind, namespace: "payments", name, uid: null });
const claim = (finding: { severity: StorageFinding["severity"]; next?: string }, phase = "Pending"): StorageDiagnosis => ({
	cluster: "mock-dev", subject: object("PersistentVolumeClaim"), readAt: "", omittedClaims: 0,
	claims: [{
		claim: { object: object("PersistentVolumeClaim"), state: "read" }, phase, binding: "unbound",
		findings: [{ severity: finding.severity, title: "", detail: "", next: finding.next ? object(finding.next) : null }],
		configured: [], observed: [], unknown: [], volume: null, storageClass: null, consumers: [], consumersState: "read", events: [],
	}],
});
const problems = (evidence: Partial<DetailsEvidence>) => {
	const order = sectionOrder({ imagePull: [], ...evidence });
	return order.slice(0, order.indexOf("incident"));
};

describe("section order", () => {
	test("only what explains a current problem comes before the incident summary", () => {
		expect(problems({})).toEqual([]);
		expect(problems({ storage: claim({ severity: "error" }), imagePull: [pull("container")] })).toEqual(["storage", "imagePull"]);
		// The claim waits for the Pod, so the Pod's own problem has to lead.
		expect(problems({ storage: claim({ severity: "warning", next: "Pod" }) })).toEqual([]);
		// A bound claim's warning does not stop anything that runs.
		expect(problems({ storage: claim({ severity: "warning" }, "Bound") })).toEqual([]);
		// Someone's debug container does not stop the Pod.
		expect(problems({ imagePull: [pull("ephemeral")] })).toEqual([]);
	});

	test("a profile leads when it reads something as wrong, not when a read was refused", () => {
		const profile = (change: Partial<ResourceProfile>): ResourceProfile =>
			({ title: "", readAt: "", conditions: [], facts: [], links: [], notes: [], ...change });
		const condition = (tone: ProfileTone) => ({ profile: profile({ conditions: [{ type: "Ready", status: "False", tone }] }) });
		const link = (state: ProfileLinkState) => ({ profile: profile({ links: [{ label: "Scale target", state }] }) });
		expect(problems(condition("attention"))).toEqual(["profile"]);
		// An idle scaler reports Active=False, and that is how it should be.
		expect(problems(condition("neutral"))).toEqual([]);
		for (const state of ["missing", "replaced", "unowned"] as const) expect(problems(link(state))).toEqual(["profile"]);
		for (const state of ["found", "denied", "unavailable", "unsupported", "notSet"] as const) expect(problems(link(state))).toEqual([]);
		expect(problems({ profile: null })).toEqual([]);
		// A workload leads with its Certificate's failure, but not with one of an earlier generation.
		const certificate = (stale: boolean) =>
			({ profile: profile({ links: [{ label: "Certificate", state: "found", condition: { type: "Ready", status: "False", tone: "attention", stale } }] }) });
		expect(problems(certificate(false))).toEqual(["profile"]);
		expect(problems(certificate(true))).toEqual([]);

		const signal = { id: "condition:Ready", label: "Condition", value: "Ready=False", tone: "error", source: "condition" } satisfies IncidentSignal;
		expect(unexplainedSignals({ imagePull: [], ...condition("attention") }, [signal])).toEqual([]);
		expect(unexplainedSignals({ imagePull: [], ...condition("neutral") }, [signal])).toEqual([signal]);

		// The section shows an earlier generation's value as neutral.
		const stale = (links: ResourceProfile["links"]) => ({ profile: profile({ conditions: [{ type: "Ready", status: "False", tone: "attention", stale: true }], links }) });
		expect(problems(stale([]))).toEqual([]);
		// Another link still leads, and does not state the condition.
		const promoted = stale([{ label: "Secret", state: "missing" }]);
		expect(problems(promoted)).toEqual(["profile"]);
		expect(unexplainedSignals({ imagePull: [], ...promoted }, [signal])).toEqual([signal]);
	});

	test("a condition is left to a section only while both reads report the same state", () => {
		const signal = { id: "condition:PodScheduled", label: "Condition", value: "PodScheduled=False · SchedulingGated · since 2026-06-29T09:12:00Z", tone: "error", source: "condition" } satisfies IncidentSignal;
		const left = (status: string, reason: string) => unexplainedSignals({
			imagePull: [],
			diagnosis: {
				cluster: "a", readAt: "", object: { cluster: "a", kind: "Pod", name: "web" }, owners: [], gaps: [],
				scheduling: { condition: { conditionType: "PodScheduled", status, reason }, events: [], requests: [], constraints: [], claims: [] },
			},
		}, [signal]);
		expect(left("False", "SchedulingGated")).toEqual([]);
		expect(left("False", "Unschedulable")).toEqual([signal]);
		expect(left("False", "Scheduling")).toEqual([signal]);
		expect(left("Unknown", "SchedulingGated")).toEqual([signal]);
	});

	test("a debug container's failed pull stays in the summary, because its evidence is below", () => {
		const signals: IncidentSignal[] = [
			{ id: "container:app:waiting", label: "app waiting", value: "ImagePullBackOff · Back-off pulling web:2", tone: "warning", source: "container" },
			{ id: "status", label: "Status", value: "ImagePullBackOff", tone: "error", source: "status" },
		];
		expect(unexplainedSignals({ imagePull: [pull("ephemeral")] }, signals)).toEqual(signals);
		expect(unexplainedSignals({ imagePull: [pull("container")] }, signals)).toEqual([]);
	});
});

describe("repeated causes", () => {
	const operations = { clusterContext: "mock-dev", kind: "Deployment", name: "operations", namespace: "operations" };
	const trace = deliveryTraceMock({ clusterContext: "mock-dev", target: { role: "workload", kind: "Deployment", namespace: "operations", name: "operations" } });
	const blocker = trace.controllers[0]?.blockers[0];
	if (!blocker) throw new Error("The mock delivery has no blocker");
	const states = (script: string, changed: Partial<DeliveryBlocker> = {}) =>
		rolloutStates({ imagePull: [], rollout: mockRolloutDiagnosis(operations, script) }, { ...blocker, ...changed });

	test("Delivery points to Rollout only when both report the same reason for the same container and Pod", () => {
		expect(states("")).toBe(true);
		// Rollout reports another reason, so both have to stay visible.
		expect(states("rollout-denied")).toBe(false);
		expect(states("rollout-recovered")).toBe(false);
		const [evidence] = blocker.evidence;
		if (!evidence) throw new Error("The mock blocker names no evidence");
		expect(states("", { evidence: [{ ...evidence, object: { ...evidence.object, uid: "recreated" } }] })).toBe(false);
		expect(states("", { evidence: [{ ...evidence, field: "status.initContainerStatuses[app].state" }] })).toBe(false);
		expect(states("", { kind: "source" })).toBe(false);
	});

	test("a message is left out only where the same words are quoted", () => {
		const evidence = { imagePull: [pull("container")] };
		expect(sectionStating(evidence, "Back-off pulling web:2")).toBe("imagePull");
		expect(sectionStating(evidence, "Back-off pulling web:2.1")).toBeUndefined();
	});

	test("the summary leaves a container's failure to Rollout only when both say the same", () => {
		const rollout = mockRolloutDiagnosis(operations, "");
		const [failure] = rollout.failures;
		if (!failure) throw new Error("The mock rollout has no failure");
		const signal = (container: string, value: string) => ({ id: `container:${container}:waiting`, label: `${container} waiting`, value, tone: "error", source: "container" }) satisfies IncidentSignal;
		const same = signal("app", `${failure.reason} · ${failure.message}`);
		const others = [signal("app", "ImagePullBackOff · Back-off pulling image"), signal("sidecar", same.value)];
		const uid = failure.pods[0]?.uid;
		expect(unexplainedSignals({ uid, imagePull: [], rollout }, [same, ...others])).toEqual(others);
		// The rollout does not list a Pod of an older revision, whatever its container reports.
		for (const other of ["older", undefined]) expect(unexplainedSignals({ uid: other, imagePull: [], rollout }, [same])).toEqual([same]);
	});

	test("the Deployment's condition explains the Deployment's signal, not the same one of its Pod", () => {
		const rollout = mockRolloutDiagnosis(operations, "");
		const [condition] = rollout.conditions;
		if (!condition) throw new Error("The mock rollout has no condition");
		const { conditionType, status, reason } = condition;
		const signal = { id: `condition:${conditionType}`, label: "Condition", value: `${conditionType}=${status}${reason ? ` · ${reason}` : ""}`, tone: "error", source: "condition" } satisfies IncidentSignal;
		const left = (uid?: string) => unexplainedSignals({ uid, imagePull: [], rollout }, [signal]);
		expect(left(rollout.deployment?.uid ?? undefined)).toEqual([]);
		expect(left(rollout.failures[0]?.pods[0]?.uid)).toEqual([signal]);
		expect(left()).toEqual([signal]);
	});
});
