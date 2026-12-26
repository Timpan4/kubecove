import type { NodeDrainOptions, PlanFailurePolicy, PlanIntent, PlanPreview, PlanRun, PlanSelectedObject } from "../../../src/lib/plans-types";
import { isAppError } from "../../../src/lib/tauri";
import { configurePlans, planCaseMock, type PlanMockState, planPreviewMock, startPlanMock } from "../../../src/lib/tauri-dev-mock-plans";
import { mockPickedProject } from "../../../src/lib/tauri-dev-mock-manifest-projects";
import type { AppError } from "../../../src/lib/types";

/** What the backend answers to one intent in one state. The GPUI client must send exactly this intent. */
interface PlanCase {
	state: PlanMockState;
	intent: PlanIntent;
	onFailure: PlanFailurePolicy;
	refusal?: AppError;
	preview?: PlanPreview;
	/** `runs`: the run exists although its answer was lost. */
	startError?: { error: AppError | { message: string }; runs: boolean };
	frames: PlanRun[];
	stopFrames: PlanRun[];
	allowFrames: PlanRun[];
}

const deployment = (namespace: string, name: string): PlanSelectedObject => ({ apiVersion: "apps/v1", kind: "Deployment", namespace, name, uid: `mock-uid-${name}` });
const certManager = deployment("cert-manager", "cert-manager");
const coredns = deployment("kube-system", "coredns");
const traefik = deployment("traefik", "traefik");
const restart = (...targets: PlanSelectedObject[]): PlanIntent => ({ source: "bulkAction", action: "restart", targets });
const drain = (options: NodeDrainOptions): PlanIntent => ({ source: "nodeDrain", node: "dev-control-plane", uid: "mock-uid-node-dev-control-plane", options });
const deleteBoth: PlanIntent = {
	source: "bulkAction", action: "delete", targets: [
		{ ...deployment("payments", "checkout-worker"), uid: "mock-checkout-worker" },
		{ apiVersion: "v1", kind: "Pod", namespace: "payments", name: "checkout-worker-6bfbd7d5dd-9qj2f", uid: "mock-uid-checkout-worker" },
	],
};
const allowed: NodeDrainOptions = { ignoreDaemonSets: true, deleteEmptyDirData: true, evictUnmanaged: false };

/** Without an entry, the plain manifests of the project. */
const manifests = (kustomizeEntry?: string): PlanIntent => ({ source: "manifests", files: mockPickedProject.files, ...(kustomizeEntry !== undefined && { kustomizeEntry }) });

/** Every review that `scenarios/plans.json` and `scenarios/manifest-projects.json` ask for. */
const REVIEWS: [state: PlanMockState, intent: PlanIntent, onFailure?: PlanFailurePolicy][] = [
	["ready", restart(certManager, coredns)],
	["ready", deleteBoth],
	["denied-item", restart(certManager, coredns, traefik)],
	["blocked", restart(certManager, coredns)],
	["review-refused", restart(certManager, coredns)],
	["changed-after-review", restart(certManager, coredns, traefik)],
	["changed-after-review", restart(certManager, coredns, traefik), "continue"],
	["unconfirmed", restart(certManager, coredns, traefik)],
	["unconfirmed", restart(certManager, coredns, traefik), "continue"],
	["start-refused", restart(certManager)],
	["lost-start-answer", restart(certManager, coredns)],
	["ready", drain({ ...allowed, deleteEmptyDirData: false, podTimeoutSeconds: 120 })],
	["ready", drain({ ...allowed, podTimeoutSeconds: 120 })],
	["budget-refuses", drain(allowed)],
	["ready", manifests("overlays/production")],
	["ready", manifests()],
];

function exportCase(clusterContext: string, state: PlanMockState, intent: PlanIntent, onFailure: PlanFailurePolicy): PlanCase {
	const request = { clusterContext, intent, onFailure };
	const none = { state, intent, onFailure, frames: [], stopFrames: [], allowFrames: [] };
	configurePlans(state);
	let preview: PlanPreview;
	try {
		preview = planPreviewMock(request);
	} catch (error) {
		if (!isAppError(error)) throw error;
		return { ...none, refusal: error };
	}
	if (!preview.reviewId) return { ...none, preview };
	let startError: PlanCase["startError"];
	try {
		startPlanMock(preview.reviewId);
	} catch (error) {
		if (isAppError(error)) return { ...none, preview, startError: { error, runs: false } };
		if (!(error instanceof Error)) throw error;
		startError = { error: { message: error.message }, runs: true };
	}
	return { ...none, ...planCaseMock(state, request), ...(startError && { startError }) };
}

/** Fixture for the GPUI driver. Multi-object reviewed Plans (ADR 0045) and Node drain (ADR 0046). */
export function exportPlans(clusterContext: string) {
	try {
		return { cases: REVIEWS.map(([state, intent, onFailure = "stop"]) => exportCase(clusterContext, state, intent, onFailure)) };
	} finally {
		configurePlans("ready");
	}
}
