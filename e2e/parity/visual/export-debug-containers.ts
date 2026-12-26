import type { DebugContainerObservation, DebugContainerPreview, DebugContainerRequest, DebugContainerResult, DebugContainerState, DebugPodTarget } from "../../../src/lib/debug-containers-types";
import { isAppError } from "../../../src/lib/tauri";
import { resources } from "../../../src/lib/tauri-dev-mock-data";
import {
	configureDebugContainers,
	debugContainerStateMock,
	debugContainerStatusMock,
	executeDebugContainerMock,
	previewDebugContainerMock,
	startMockDebugAttach,
} from "../../../src/lib/tauri-dev-mock-debug-containers";
import { stopMockExec } from "../../../src/lib/tauri-dev-mock-session-controls";
import type { AppError, PodExecSessionMessage, PodExecSessionSummary } from "../../../src/lib/types";

const POD = "payments-api-7d9c9b7f8d-k2r9p";
const KUBELET = { pending: "ready", failing: "image-pull-failing", running: "running", exited: "exited" } as const;

function refusal(call: () => void): AppError {
	try {
		call();
	} catch (error) {
		if (!isAppError(error)) throw error;
		return error;
	}
	throw new Error("The debug container mock did not refuse");
}

/** One review, both answers to its submission, what the kubelet can report, and the attached terminal. */
interface Review {
	request: DebugContainerRequest;
	preview: DebugContainerPreview;
	accepted: DebugContainerResult;
	unconfirmed: DebugContainerResult;
	observations: Record<keyof typeof KUBELET | "missing", DebugContainerObservation>;
	attach: { summary: PodExecSessionSummary; messages: PodExecSessionMessage[] };
}

/** `earlier` reviews since the setup pick the container's name. */
function exportReview(request: DebugContainerRequest, earlier: number): Review {
	const review = () => {
		configureDebugContainers("ready");
		for (let index = 0; index < earlier; index++) previewDebugContainerMock(request);
		return previewDebugContainerMock(request);
	};
	const { target } = request;
	const observe = (container: string) => debugContainerStatusMock({ target, container });
	const lost = review();
	configureDebugContainers("lost-answer-missing");
	const unconfirmed = executeDebugContainerMock(lost.reviewId);
	const missing = observe(lost.container);
	const preview = review();
	const accepted = executeDebugContainerMock(preview.reviewId);
	const pending = observe(preview.container);
	configureDebugContainers(KUBELET.failing);
	const failing = observe(preview.container);
	configureDebugContainers(KUBELET.exited);
	const exited = observe(preview.container);
	configureDebugContainers(KUBELET.running);
	const running = observe(preview.container);
	const messages: PodExecSessionMessage[] = [];
	const summary = startMockDebugAttach(
		{ target, container: preview.container, terminalSize: { cols: 100, rows: 32 } },
		{ onmessage: (message) => messages.push(message) },
	);
	const attach = { summary, messages: [...messages] };
	stopMockExec(summary.id);
	return { request, preview, accepted, unconfirmed, observations: { pending, failing, running, exited, missing }, attach };
}

/** Every state, review, refusal, answer and status of the mock Pod, for the GPUI fixture to replay. */
export function exportDebugContainers(clusterContext: string) {
	const pod = resources.find(({ name, cluster }) => name === POD && cluster === clusterContext);
	if (!pod?.namespace || !pod.uid) throw new Error(`Debug container fixture ${clusterContext}/${POD} has no UID`);
	const target: DebugPodTarget = { clusterContext, namespace: pod.namespace, podName: POD, podUid: pod.uid };
	const stateIn = (state: "ready" | "denied" | "mirror"): DebugContainerState => {
		configureDebugContainers(state);
		return debugContainerStateMock({ target });
	};
	const standard: DebugContainerRequest = { target, image: "docker.io/library/busybox:1.38.0", targetContainer: "app", shell: "sh", profile: "general" };
	const restricted: DebugContainerRequest = { target, image: "registry.example.com/tools/debug", shell: "bash", profile: "restricted" };
	const refused = (state: "changed-after-review" | "replaced-after-review" | "denied-after-review") => {
		configureDebugContainers("ready");
		const { reviewId } = previewDebugContainerMock(standard);
		configureDebugContainers(state);
		return refusal(() => executeDebugContainerMock(reviewId));
	};
	try {
		const states = { ready: stateIn("ready"), denied: stateIn("denied"), mirror: stateIn("mirror") };
		configureDebugContainers("replaced");
		const replaced = refusal(() => debugContainerStateMock({ target }));
		configureDebugContainers("admission-refused");
		const admissionRefused = refusal(() => previewDebugContainerMock(standard));
		return {
			states,
			replaced,
			admissionRefused,
			refusals: { changed: refused("changed-after-review"), replaced: refused("replaced-after-review"), denied: refused("denied-after-review") },
			reviews: [exportReview(standard, 0), exportReview(standard, 1), exportReview(restricted, 0)],
		};
	} finally {
		configureDebugContainers("base");
	}
}
