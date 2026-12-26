import type {
	DebugAttachRequest,
	DebugContainerObservation,
	DebugContainerPhase,
	DebugContainerPreview,
	DebugContainerRequest,
	DebugContainerResult,
	DebugContainerState,
	DebugContainerStateRequest,
	DebugContainerStatus,
	DebugContainerStatusRequest,
	DebugImage,
	DebugPermission,
	DebugPodTarget,
	DebugProfile,
	DebugSecuritySetting,
} from "./debug-containers-types";
import type { StreamChannel } from "./stream-channel";
import { now, source } from "./tauri-dev-mock-data";
import { openMockExec } from "./tauri-dev-mock-session-controls";
import type { PodExecSessionMessage, PodExecSessionSummary } from "./types";

// Reviewed ephemeral debug containers (`e2e/parity/scenarios/debug-containers.json`).
// Texts read as `commands/debug_containers` writes them.

export const DEBUG_CONTAINER_STATES = [
	/** A debug container runs right after it is added. */
	"base",
	/** The Pod allows a debug container, and a new one stays pending until a scenario says so. */
	"ready",
	/** RBAC denies the change to the Pod. */
	"denied",
	/** A mirror Pod, which the API server does not own. */
	"mirror",
	/** The Pod sets `hostPID` and `hostNetwork`. */
	"host-namespaces",
	/** Another Pod has the name. */
	"replaced",
	/** Admission refuses the server dry run. */
	"admission-refused",
	/** The Pod, its identity or the permission changes after the review. */
	"changed-after-review",
	"replaced-after-review",
	"denied-after-review",
	/** The answer to the next submission is lost, and the container is or is not in the Pod. */
	"lost-answer-stored",
	"lost-answer-missing",
	/** What the kubelet reports about every debug container that was added. */
	"image-pull-failing",
	"running",
	"exited",
] as const;
export type DebugContainerMockState = (typeof DEBUG_CONTAINER_STATES)[number];

const NAMES = ["kubecove-debug-7f3a1", "kubecove-debug-b20c4", "kubecove-debug-e91d8"];
const FINISHED_AT = "2026-06-29T10:04:00Z";
const IMAGES: DebugImage[] = [
	{ reference: "docker.io/library/busybox:1.38.0", purpose: "Small set of basic tools", shells: ["sh"] },
	{ reference: "docker.io/library/alpine:3.25.1", purpose: "Basic tools and a package manager", shells: ["sh"] },
	{ reference: "docker.io/nicolaka/netshoot:v0.17", purpose: "Network troubleshooting tools", shells: ["bash", "sh"] },
];
const PERMISSIONS = ["patch pods/ephemeralcontainers", "create pods/attach", "get pods/attach"];
const SECURITY = {
	general: [{ field: "capabilities.add", value: "SYS_PTRACE" }],
	baseline: [],
	restricted: [
		{ field: "allowPrivilegeEscalation", value: "false" },
		{ field: "capabilities.drop", value: "ALL" },
		{ field: "runAsNonRoot", value: "true" },
		{ field: "runAsUser", value: "65532" },
		{ field: "seccompProfile.type", value: "RuntimeDefault" },
	],
} satisfies Record<DebugProfile, DebugSecuritySetting[]>;
const NODE_WARNINGS = [
	"This Pod sets hostPID, so the shell sees every process on the Node, also when a target container is chosen. With enough rights it can reach the Node's files and the Secrets of other Pods.",
	"This Pod sets hostNetwork, so the shell uses the Node's network. It can reach services that listen only on the Node itself.",
];
const REPLACED = "The Pod was replaced. Open the new Pod to add a debug container.";

interface Added {
	pod: string;
	status: DebugContainerStatus;
}

let allowed = true;
let mirror = false;
let hostNamespaces = false;
let replaced = false;
let refuseAdmission = false;
/** What the next submission meets, besides an unchanged Pod. */
let refusal: "changed" | "replaced" | "denied" | null = null;
let loseAnswer: "stored" | "missing" | null = null;
let phase: DebugContainerPhase | "failing" = "running";
let submissions = 0;
let reads = 0;
let reviews = 0;
let pending: DebugContainerPreview | null = null;
/** The last review that was submitted. */
let used: string | undefined;
let added: Added[] = [];

function reset() {
	allowed = true;
	mirror = false;
	hostNamespaces = false;
	replaced = false;
	refuseAdmission = false;
	refusal = null;
	loseAnswer = null;
	phase = "pending";
	submissions = 0;
	reads = 0;
	reviews = 0;
	pending = null;
	used = undefined;
	added = [];
}

export function configureDebugContainers(next: DebugContainerMockState): void {
	switch (next) {
		case "base":
			reset();
			phase = "running";
			break;
		case "ready": reset(); break;
		case "denied": reset(); allowed = false; break;
		case "mirror": reset(); mirror = true; break;
		case "host-namespaces": reset(); hostNamespaces = true; break;
		case "replaced": reset(); replaced = true; break;
		case "admission-refused": reset(); refuseAdmission = true; break;
		case "changed-after-review": refusal = "changed"; break;
		case "replaced-after-review": refusal = "replaced"; break;
		case "denied-after-review": refusal = "denied"; break;
		case "lost-answer-stored": loseAnswer = "stored"; break;
		case "lost-answer-missing": loseAnswer = "missing"; break;
		case "image-pull-failing": phase = "failing"; break;
		case "running": phase = "running"; break;
		case "exited": phase = "terminated"; break;
	}
}

/** Writes that reached Kubernetes since the last setup, for scenarios that must send none or one. */
export const debugContainerSubmissions = () => submissions;
/** Reads of what the Pod allows since the last setup. */
export const debugContainerReads = () => reads;

const validation = (message: string) => ({ kind: "validation", message });
const podKey = ({ clusterContext, namespace, podName }: DebugPodTarget) => `${clusterContext}/${namespace}/${podName}`;
const title = ({ namespace, podName }: DebugPodTarget) => `Pod ${namespace}/${podName}`;

function permissions(): DebugPermission[] {
	return PERMISSIONS.map((requiredPermission) => {
		const granted = allowed || requiredPermission !== PERMISSIONS[0];
		return { allowed: granted, reason: granted ? "Allowed" : `Kubernetes denied ${requiredPermission}.`, requiredPermission };
	});
}

/** The container as the kubelet reports it now. */
function observed(status: DebugContainerStatus): DebugContainerStatus {
	const idle = { ...status, failing: false, attachable: false };
	switch (phase) {
		case "failing": return {
			...idle, phase: "waiting", failing: true, reason: "ImagePullBackOff",
			message: `Back-off pulling image "${status.image}"`,
		};
		case "running": return { ...idle, phase, startedAt: now, attachable: true };
		case "terminated": return { ...idle, phase, reason: "Completed", startedAt: now, finishedAt: FINISHED_AT, exitCode: 0 };
		case "pending":
		case "waiting": return { ...idle, phase };
	}
}

const containersOf = (target: DebugPodTarget) => added.filter(({ pod }) => pod === podKey(target)).map(({ status }) => observed(status));

export function debugContainerStateMock({ target }: DebugContainerStateRequest): DebugContainerState {
	reads += 1;
	if (replaced) throw validation(REPLACED);
	const granted = permissions();
	const blockedReason = mirror ? `${title(target)} is a mirror Pod. The kubelet runs it from a file on its Node, so Kubernetes cannot add a container to it.` : undefined;
	return {
		target,
		available: !blockedReason && granted.every((permission) => permission.allowed),
		...(blockedReason && { blockedReason }),
		permissions: granted,
		images: IMAGES,
		targetContainers: [{ name: "app", running: true }, { name: "sidecar", running: true }],
		defaultTargetContainer: "app",
		sharesProcessNamespace: false,
		hostProcesses: hostNamespaces,
		debugContainers: containersOf(target),
	};
}

function warnings({ image, targetContainer, target }: DebugContainerRequest): string[] {
	const vetted = IMAGES.some(({ reference }) => reference === image);
	const name = image.slice(image.lastIndexOf("/") + 1);
	const floating = !image.includes("@") && (!name.includes(":") || name.endsWith(":latest"));
	return [
		...(hostNamespaces ? NODE_WARNINGS : []),
		...(targetContainer && !hostNamespaces ? [`The shell may read the environment and files of ${targetContainer} through its processes, including mounted Secrets.`] : []),
		...(vetted ? [] : ["This image is not on KubeCove's list. Use one that you trust."]),
		...(floating ? ["This image has no fixed version, so a later pull can run other content."] : []),
		`ReplicaSet ${target.podName.split("-").slice(0, -1).join("-")} controls this Pod. Its template does not change, and a replacement Pod has no debug container.`,
	];
}

export function previewDebugContainerMock(request: DebugContainerRequest): DebugContainerPreview {
	const { image, profile, shell, target, targetContainer } = request;
	pending = null;
	if (replaced) throw validation(REPLACED);
	if (mirror) throw validation(debugContainerStateMock({ target }).blockedReason ?? "");
	if (!/^[a-z0-9][\w.:/@-]*$/.test(image)) throw validation("Enter an image reference such as registry.example.com/tools/debug:1.0.");
	const denied = permissions().find((permission) => !permission.allowed);
	if (denied) throw { kind: "forbidden", message: denied.reason };
	if (refuseAdmission) {
		throw {
			kind: "admissionDenied",
			message: `Admission refused the debug container: pods "${target.podName}" is forbidden: violates PodSecurity "restricted:latest": unrestricted capabilities (container "${NAMES[0]}" must set securityContext.capabilities.drop=["ALL"])`,
		};
	}
	const container = NAMES[reviews % NAMES.length] ?? "kubecove-debug-00000";
	const command = `/bin/${shell}`;
	const joined = targetContainer ? `the processes of ${targetContainer}` : "only its own processes";
	const processes = hostNamespaces ? "every process on the Node" : joined;
	reviews += 1;
	pending = {
		reviewId: `mock-debug-review-${reviews}`,
		target,
		resourceVersion: "41",
		container,
		image,
		command: [command],
		profile,
		...(targetContainer && { targetContainer }),
		processNamespace: hostNamespaces ? "Node" : (targetContainer ?? "Not shared"),
		effect: `Add the ephemeral container ${container} to ${title(target)}. It runs ${command}, ${hostNamespaces ? "uses the network of the Node" : "shares the Pod's network"} and sees ${processes}.`,
		persistence: "This container stays in the Pod until the Pod is deleted. Kubernetes cannot remove or change it. Ending its shell stops it, and it never restarts.",
		security: SECURITY[profile],
		admissionChanges: [],
		warnings: warnings(request),
		permissions: permissions(),
	};
	return pending;
}

export function executeDebugContainerMock(reviewId: string | undefined): DebugContainerResult {
	if (reviewId && used === reviewId) {
		throw { kind: "confirmationRequired", message: "This review was already submitted, so its result is not known here. Check the Pod before you start a new review." };
	}
	const review = pending;
	if (!review || review.reviewId !== reviewId) {
		throw { kind: "confirmationRequired", message: "Nothing was written. Debug container review is missing, superseded, or already used" };
	}
	pending = null;
	used = reviewId;
	const refused = refusal;
	refusal = null;
	switch (refused) {
		case "changed": throw validation(`Nothing was written. ${title(review.target)} changed since the review. Review the debug container again.`);
		case "replaced": throw validation(`Nothing was written. ${REPLACED}`);
		case "denied": throw { kind: "forbidden", message: `Nothing was written. Kubernetes denied ${PERMISSIONS[0]}.` };
		case null: break;
	}
	submissions += 1;
	const lost = loseAnswer;
	loseAnswer = null;
	if (lost !== "missing") {
		added.push({
			pod: podKey(review.target),
			status: {
				name: review.container,
				image: review.image,
				...(review.targetContainer && { targetContainer: review.targetContainer }),
				phase: "pending",
				failing: false,
				attachable: false,
			},
		});
	}
	return {
		target: review.target,
		container: review.container,
		submission: lost ? "unconfirmed" : "accepted",
		message: lost
			? "The answer from Kubernetes was lost, so the container may or may not be in the Pod. KubeCove does not send it again. Check the Pod before you start a new review."
			: "Kubernetes added the container to the Pod. This does not show that it started.",
		submittedAt: "2026-06-29T10:00:04.512Z",
	};
}

export function debugContainerStatusMock({ container, target }: DebugContainerStatusRequest): DebugContainerObservation {
	if (replaced) return { pod: "replaced", observedAt: now };
	const found = containersOf(target).find(({ name }) => name === container);
	return { pod: "current", ...(found && { container: found }), observedAt: now };
}

export function startMockDebugAttach(request: DebugAttachRequest, channel: Pick<StreamChannel<PodExecSessionMessage>, "onmessage">): PodExecSessionSummary {
	const { container, target, terminalSize } = request;
	if (!containersOf(target).some(({ attachable, name }) => attachable && name === container)) throw new Error(`Debug container ${container} is not running`);
	return openMockExec({
		clusterContext: target.clusterContext, kubeconfigSourceKey: source.sourceKey, namespace: target.namespace, podName: target.podName,
		container, command: [], attach: true, stdin: true, tty: true, terminalCols: terminalSize.cols, terminalRows: terminalSize.rows,
	}, channel, `Attached to ${container}\r\n/ # `);
}

interface DebugContainerArgs {
	request?: object;
	confirmation?: { reviewId?: string };
	channel?: object;
}

export const debugContainersHandlers = {
	// SAFETY: only the typed wrappers in `tauri-debug-containers.ts` invoke these commands.
	get_debug_container_state: (args: DebugContainerArgs) => debugContainerStateMock(args.request as DebugContainerStateRequest),
	// SAFETY: the typed preview wrapper sends a complete request.
	preview_debug_container: (args: DebugContainerArgs) => previewDebugContainerMock(args.request as DebugContainerRequest),
	execute_debug_container: (args: DebugContainerArgs) => executeDebugContainerMock(args.confirmation?.reviewId),
	// SAFETY: the typed status wrapper sends a complete request.
	get_debug_container_status: (args: DebugContainerArgs) => debugContainerStatusMock(args.request as DebugContainerStatusRequest),
	start_debug_attach_session: (args: DebugContainerArgs) =>
		// SAFETY: the typed attach wrapper sends a complete request and its exec message channel.
		startMockDebugAttach(args.request as DebugAttachRequest, args.channel as Pick<StreamChannel<PodExecSessionMessage>, "onmessage">),
};
