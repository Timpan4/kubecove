import { DEBUG_CONTAINER_STATES } from "../../src/lib/tauri-dev-mock-debug-containers";
import { boolean, count, noPayload, oneOf, string, strings, type StepParsers, withOptional } from "./contract-values";

const PROFILES = ["General", "Baseline", "Restricted"] as const;

/**
 * Reviewed ephemeral debug containers (ADR 0048). They start in the Exec tab of an open Pod. The
 * attached terminal uses the shared exec and dock steps.
 */
export const debugContainersSteps = {
	/** Scripts the Pod, the permission and the kubelet, before or after a review. */
	configureDebugContainers: (item) => ({ state: oneOf(DEBUG_CONTAINER_STATES, item.state, "a debug container state") }),
	/** How many writes reached Kubernetes since the last setup. */
	expectDebugSubmissions: (item) => ({ count: count(item.count) }),
	/** How often the Pod's debug state was read since the last setup. Opening Details alone reads nothing. */
	expectDebugReads: (item) => ({ count: count(item.count) }),
	openDebugContainer: noPayload,
	/** The setup form. `targetHint` says whose processes the shell sees, and `reason` why no review can start. */
	expectDebugSetup: (item) => withOptional(
		{ enabled: boolean(item.enabled) },
		{
			images: item.images === undefined ? undefined : strings(item.images, false),
			image: item.image === undefined ? undefined : string(item.image),
			target: item.target === undefined ? undefined : string(item.target),
			shell: item.shell === undefined ? undefined : string(item.shell),
			profile: item.profile === undefined ? undefined : oneOf(PROFILES, item.profile, "a debug profile"),
			targetHint: item.targetHint === undefined ? undefined : string(item.targetHint),
			reason: item.reason === undefined ? undefined : string(item.reason),
		},
	),
	/** Changes only the named choices. `customImage` types a reference, and target `None` shares no processes. */
	setDebugOptions: (item) => withOptional({}, {
		image: item.image === undefined ? undefined : string(item.image),
		customImage: item.customImage === undefined ? undefined : string(item.customImage),
		target: item.target === undefined ? undefined : string(item.target),
		shell: item.shell === undefined ? undefined : oneOf(["/bin/sh", "/bin/bash"], item.shell, "a debug shell"),
		profile: item.profile === undefined ? undefined : oneOf(PROFILES, item.profile, "a debug profile"),
	}),
	reviewDebugContainer: noPayload,
	expectDebugReview: (item) => ({ title: string(item.title), context: string(item.context), effect: string(item.effect), persistence: string(item.persistence) }),
	/** Every line under one heading of the review, in order. A labelled value reads `Label: value`. */
	expectDebugReviewSection: (item) => ({ section: string(item.section), lines: strings(item.lines, false) }),
	/** A refused preview or submission. Nothing was added. */
	expectDebugError: (item) => ({ text: string(item.text) }),
	submitDebugReview: noPayload,
	cancelDebugReview: noPayload,
	reviewDebugAgain: noPayload,
	/** What Kubernetes answered. It never says that the container runs. */
	expectDebugSubmission: (item) => ({ title: string(item.title), message: string(item.message) }),
	checkDebugContainer: noPayload,
	/** One row of the Pod's debug containers. `attach` is whether Attach is enabled, and `facts` the image and the processes it sees. */
	expectDebugContainer: (item) => withOptional(
		{ name: string(item.name), status: string(item.status), attach: boolean(item.attach) },
		{
			facts: item.facts === undefined ? undefined : string(item.facts),
			message: item.message === undefined ? undefined : string(item.message),
		},
	),
	/** The Pod does not have the container of an unconfirmed request. */
	expectDebugContainerMissing: (item) => ({ name: string(item.name), text: string(item.text) }),
	attachDebugContainer: (item) => ({ name: string(item.name) }),
} satisfies StepParsers;
