// Flux image automation and notification fixtures for the browser mocks: a policy whose tag
// never reached the tracked branch, one that is running, and an alert with a missing source.
import type { DeliveryObjectRef, DeliveryPod, DeliveryStatusFact } from "./delivery-types";
import type { FluxAutomationTrace, FluxImagePath, FluxImageStep, FluxTraceObject, FluxTraceRole } from "./flux-automation-types";
import { gitOpsSelectionResource } from "./gitops-resource";
import type { MockArgs } from "./tauri-dev-mock-contract";
import { mockHealthAssessment, now } from "./tauri-dev-mock-data";
import type { FluxResourceKind, FluxResourceSummary, ResourceSummary } from "./types";

const NAMESPACE = "flux-system";
const IMAGE_GROUP = "image.toolkit.fluxcd.io";
const NOTIFICATION_GROUP = "notification.toolkit.fluxcd.io";
const WEB_IMAGE = "ghcr.io/example/storefront";
const API_IMAGE = "ghcr.io/example/payments-api";
const PUSHED = "9f1c2ab47de03b5586ac10d2e7f4b9835c6d7e80";
const DIGEST = "sha256:5d1f0c6be1a94f27b8cbd2a7e90f3d4412c7a85be6fd03918a24cc7be1905d3f";

function kind(group: string, version: string, name: string, plural: string, category: string): FluxResourceKind {
	return { group, version, apiVersion: `${group}/${version}`, kind: name, plural, namespaced: true, category };
}

const repositoryKind = kind(IMAGE_GROUP, "v1", "ImageRepository", "imagerepositories", "Image Automation");
const policyKind = kind(IMAGE_GROUP, "v1", "ImagePolicy", "imagepolicies", "Image Automation");
const automationKind = kind(IMAGE_GROUP, "v1", "ImageUpdateAutomation", "imageupdateautomations", "Image Automation");
const providerKind = kind(NOTIFICATION_GROUP, "v1beta3", "Provider", "providers", "Notifications");
const alertKind = kind(NOTIFICATION_GROUP, "v1beta3", "Alert", "alerts", "Notifications");
const receiverKind = kind(NOTIFICATION_GROUP, "v1", "Receiver", "receivers", "Notifications");

export const fluxAutomationKinds = [providerKind, alertKind, receiverKind, repositoryKind, policyKind, automationKind];

function row(resourceKind: FluxResourceKind, name: string, ready?: { status: "True" | "False"; reason: string; message: string }): FluxResourceSummary {
	const health = ready ? (ready.status === "True" ? "healthy" : "degraded") : "unknown";
	return {
		cluster: "mock-dev",
		name,
		namespace: NAMESPACE,
		age: "31d",
		resourceKind,
		healthAssessment: mockHealthAssessment(health, ready?.status ?? "Not reported"),
		...(ready && { readyStatus: ready.status, readyReason: ready.reason, message: ready.message }),
		inventory: [],
	};
}

const PUSH_FAILURE = "failed to update source: failed to push to remote: authorization failed";

export const fluxAutomationResources: FluxResourceSummary[] = [
	row(repositoryKind, "storefront", { status: "True", reason: "Succeeded", message: "successful scan: found 42 tags" }),
	row(policyKind, "storefront", { status: "True", reason: "Succeeded", message: `Latest image tag for ${WEB_IMAGE} resolved to 2.4.1` }),
	row(policyKind, "payments-api", { status: "True", reason: "Succeeded", message: `Latest image tag for ${API_IMAGE} resolved to 1.9.0` }),
	row(automationKind, "release-images", { status: "False", reason: "GitOperationFailed", message: PUSH_FAILURE }),
	row(receiverKind, "github-push", { status: "True", reason: "Succeeded", message: "Receiver initialized for path: (hidden)" }),
	row(alertKind, "on-call"),
	row(providerKind, "team-chat"),
];

/** The summary the details read returns for one of the rows above. */
export function fluxAutomationRow(kindName: string | undefined, name: string | undefined): ResourceSummary | undefined {
	const item = fluxAutomationResources.find((candidate) => candidate.resourceKind.kind === kindName && candidate.name === name);
	return item && gitOpsSelectionResource({ type: "flux", item });
}

function ref(resourceKind: Pick<FluxResourceKind, "apiVersion" | "kind">, name: string, namespace = NAMESPACE): DeliveryObjectRef {
	return { cluster: "mock-dev", apiVersion: resourceKind.apiVersion, kind: resourceKind.kind, namespace, name, uid: `mock-${resourceKind.kind.toLowerCase()}-${name}` };
}

const GIT = { apiVersion: "source.toolkit.fluxcd.io/v1", kind: "GitRepository" };
const KUSTOMIZATION = { apiVersion: "kustomize.toolkit.fluxcd.io/v1", kind: "Kustomization" };

type Fact = [label: string, value: string, field: string, recordedAt?: string, message?: string];

function traced(role: FluxTraceRole, object: DeliveryObjectRef, facts: Fact[]): FluxTraceObject {
	return {
		role,
		object,
		facts: facts.map(([label, value, field, recordedAt, message]): DeliveryStatusFact => ({
			label,
			value,
			...(message !== undefined && { message }),
			evidence: { basis: field.startsWith("spec") ? "declared" : "controllerReport", object, field, ...(recordedAt !== undefined && { recordedAt }) },
		})),
	};
}

function ready(status: string, message: string, recordedAt?: string): Fact {
	return ["Ready", status, "status.conditions[Ready]", recordedAt, message];
}

function step(kind: FluxImageStep["kind"], state: FluxImageStep["state"], message: string): FluxImageStep {
	return { kind, state, message, evidence: [] };
}

function pod(namespace: string, name: string, image: string, digest: string): DeliveryPod {
	const container = image.split("/").at(-1)?.split(":")[0] ?? "app";
	return {
		object: { cluster: "mock-dev", apiVersion: "v1", kind: "Pod", namespace, name, uid: `mock-pod-${name}` },
		ready: true,
		containers: [{ name: container, image, imageId: `${image.split(":")[0]}@${digest}`, ready: true }],
	};
}

const source = traced("source", ref(GIT, "platform"), [
	["Follows branch", "main", "spec.ref.branch"],
	["Artifact revision", `main@sha1:${PUSHED}`, "status.artifact.revision", "2026-06-28T16:21:08Z"],
	ready("True", "Succeeded: stored artifact for the latest revision", "2026-06-28T16:21:08Z"),
]);

const automation = traced("automation", ref(automationKind, "release-images"), [
	["Reads branch", "main", "spec.git.checkout.ref.branch"],
	["Pushes to", "main", "spec.git.push.branch"],
	["Last run", "Completed", "status.lastAutomationRunTime", "2026-06-29T09:10:00Z"],
	["Last pushed commit", PUSHED.slice(0, 12), "status.lastPushCommit", "2026-06-28T16:20:31Z"],
	ready("False", `GitOperationFailed: ${PUSH_FAILURE}`, "2026-06-29T09:20:04Z"),
]);

const HOLD = `It reports GitOperationFailed: ${PUSH_FAILURE}.`;

const storefront: FluxImagePath = {
	summary: "Commit is the first step that has not happened.",
	firstMissing: "commit",
	steps: [
		step("selection", "done", `ImagePolicy ${NAMESPACE}/storefront selected 2.4.1.`),
		step("commit", "notDone", `ImageUpdateAutomation ${NAMESPACE}/release-images has not completed a run with 2.4.1. It last processed 2.4.0. ${HOLD}`),
		step("fetch", "notDone", "There is no pushed commit for this tag to fetch."),
		step("deployment", "notDone", "0 of 1 containers with this image run 2.4.1."),
	],
	objects: [
		traced("repository", ref(repositoryKind, "storefront"), [
			["Image", WEB_IMAGE, "spec.image"],
			["Last scan", "42 tags", "status.lastScanResult", "2026-06-29T09:55:12Z"],
			ready("True", "Succeeded: successful scan: found 42 tags", "2026-06-29T09:12:12Z"),
		]),
		traced("policy", ref(policyKind, "storefront"), [
			["Rule", "SemVer 2.x", "spec.policy"],
			["Selected tag", "2.4.1", "status.latestRef", undefined, DIGEST],
			["Previous tag", "2.4.0", "status.observedPreviousRef"],
			ready("True", `Succeeded: Latest image tag for ${WEB_IMAGE} resolved to 2.4.1`, "2026-06-29T09:12:14Z"),
		]),
		automation,
		source,
	],
	pods: [pod("todo", "todo-web-7c8f9d6b5-h2k4x", `${WEB_IMAGE}:2.4.0`, "sha256:77aa0d5b2c9e4f1683d0be5a7c61f29438e5d6b7c80a1f92e3d4c5b6a7980f1e")],
	podsOmitted: 0,
};

const payments: FluxImagePath = {
	summary: "The selected tag is running. A commit pushed after its selection was fetched, but Flux does not report what it changed.",
	steps: [
		step("selection", "done", `ImagePolicy ${NAMESPACE}/payments-api selected 1.9.0.`),
		step("commit", "done", `ImageUpdateAutomation ${NAMESPACE}/release-images processed 1.9.0 and pushed commit ${PUSHED.slice(0, 12)} after it was selected. Flux does not report which files or images the commit changed. ${HOLD.replace("It reports", "It now reports")}`),
		step("fetch", "done", `The artifact of GitRepository ${NAMESPACE}/platform is commit ${PUSHED.slice(0, 12)}.`),
		step("deployment", "done", "1 of 1 containers with this image run 1.9.0."),
	],
	objects: [
		traced("policy", ref(policyKind, "payments-api"), [
			["Rule", "SemVer >=1.0.0", "spec.policy"],
			["Selected tag", "1.9.0", "status.latestRef"],
			["Previous tag", "1.8.3", "status.observedPreviousRef"],
			ready("True", `Succeeded: Latest image tag for ${API_IMAGE} resolved to 1.9.0`, "2026-06-28T16:18:40Z"),
		]),
		automation,
		source,
	],
	pods: [pod("payments", "payments-api-7d9c9b7f8d-x4m8v", `${API_IMAGE}:1.9.0`, "sha256:c4e19a7b30d25f68a1b9e7c04d83f26591ab7ce0f4d32816e95b0a7d6c1f8e42")],
	podsOmitted: 0,
};

const WORKLOAD_NOTE = "Flux does not report which files or workloads an automation updates. The Pods listed here only use the same image name.";
const DELIVERY_NOTE = "A Ready Provider, or a Provider without conditions, does not show that a message was delivered. Flux does not record deliveries in its API.";

const alert = traced("alert", ref(alertKind, "on-call"), [
	["Severity", "error", "spec.eventSeverity"],
	["Ready", "Not reported", "status.conditions"],
]);
const provider = traced("provider", ref(providerKind, "team-chat"), [
	["Type", "slack", "spec.type"],
	["Ready", "Not reported", "status.conditions"],
]);

function response(object: DeliveryObjectRef, parts: Partial<FluxAutomationTrace>): FluxAutomationTrace {
	return { cluster: object.cluster, readAt: now, object, identity: "nameOnly", support: "supported", imagePaths: [], notification: [], notes: [], gaps: [], ...parts };
}

const unreadRepository = { reason: "denied" as const, message: "ImageRepository payments-api: you have no permission to read it.", object: ref(repositoryKind, "payments-api") };

function parts(kindName: string, name: string): Partial<FluxAutomationTrace> {
	switch (`${kindName}/${name}`) {
		case "ImageRepository/storefront":
			return { imagePaths: [storefront], notes: [`Only the ImagePolicies in ${NAMESPACE} were read. A policy in another namespace can use this repository too.`, WORKLOAD_NOTE] };
		case "ImagePolicy/storefront":
			return { imagePaths: [storefront], notes: [WORKLOAD_NOTE] };
		case "ImagePolicy/payments-api":
			return { imagePaths: [payments], notes: [WORKLOAD_NOTE], gaps: [unreadRepository] };
		case "ImageUpdateAutomation/release-images":
			return { imagePaths: [payments, storefront], notes: [WORKLOAD_NOTE], gaps: [unreadRepository] };
		case "Alert/on-call":
			return {
				notification: [
					alert,
					traced("eventSource", ref(KUSTOMIZATION, "platform"), [
						["Applied revision", "main@sha1:6f2d1c8", "status.lastAppliedRevision"],
						ready("False", "ReconciliationFailed: Health check failed for Deployment/platform/metrics-gateway", "2026-06-29T08:41:00Z"),
					]),
					provider,
				],
				notes: [DELIVERY_NOTE],
				gaps: [{ reason: "missing", message: "HelmRelease checkout: it does not exist in this context.", object: ref({ apiVersion: "helm.toolkit.fluxcd.io/v2", kind: "HelmRelease" }, "checkout") }],
			};
		case "Provider/team-chat":
			return { notification: [provider, alert], notes: [DELIVERY_NOTE, "The address is hidden, because it can hold a token."] };
		case "Receiver/github-push":
			return {
				notification: [
					traced("receiver", ref(receiverKind, "github-push"), [
						["Type", "github", "spec.type"],
						["Events", "ping, push", "spec.events"],
						ready("True", "Succeeded: Receiver initialized for path: (hidden)", "2026-05-29T08:00:00Z"),
					]),
					traced("requested", ref(GIT, "platform"), [
						["Artifact revision", `main@sha1:${PUSHED}`, "status.artifact.revision"],
						ready("True", "Succeeded: stored artifact for the latest revision", "2026-06-28T16:21:08Z"),
					]),
				],
				notes: ["The conditions belong to the requested objects. Flux does not record whether a webhook call reached this Receiver.", "The webhook path is hidden, because it is part of what authorizes a call."],
			};
		default:
			throw new Error(`No mock Flux automation trace for ${kindName} ${name}`);
	}
}

export function fluxAutomationTraceFor(args: MockArgs): FluxAutomationTrace {
	const target = args.target;
	if (!target) throw new Error("A Flux automation trace needs a target");
	return response({ cluster: args.clusterContext ?? "mock-dev", apiVersion: target.apiVersion, kind: target.kind, namespace: target.namespace, name: target.name }, parts(target.kind, target.name));
}
