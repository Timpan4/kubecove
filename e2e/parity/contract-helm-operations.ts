import { HELM_OPERATION_STATES } from "../../src/lib/tauri-dev-mock-helm-operations";
import { boolean, count, noPayload, oneOf, string, strings, type StepParsers, withOptional } from "./contract-values";

/** Parity steps. Reviewed Helm release operations and chart sources (ADR 0050). */
export const helmOperationsSteps = {
	/** Scripts the release, the engine and the next run, before or after a review. */
	configureHelmOperations: (item) => ({ state: oneOf(HELM_OPERATION_STATES, item.state, "a Helm operation state") }),
	/** How many operations reached Kubernetes since the last setup. */
	expectHelmSubmissions: (item) => ({ count: count(item.count) }),
	/** The Release operations section of the open release. `labels` are all operations in order. */
	expectHelmOperations: (item) => ({ status: string(item.status), revision: count(item.revision), labels: strings(item.labels, false) }),
	/** `reason` is the line below a blocked operation. */
	expectHelmOperation: (item) => withOptional(
		{ label: string(item.label), enabled: boolean(item.enabled) },
		{ reason: item.reason === undefined ? undefined : string(item.reason) },
	),
	expectHelmOwner: (item) => ({ object: string(item.object), message: string(item.message), source: string(item.source) }),
	/** Upgrade, Roll back or Uninstall of the open release, or Install chart in the page header, which opens a page. */
	openHelmOperation: (item) => ({ label: string(item.label) }),
	approveHelmSource: (item) => withOptional({ name: string(item.name), url: string(item.url) }, {
		username: item.username === undefined ? undefined : string(item.username),
		password: item.password === undefined ? undefined : string(item.password),
	}),
	/** The approved source is selected, and a new source form holds nothing of the last one. */
	expectHelmSource: (item) => ({ name: string(item.name), detail: string(item.detail) }),
	/** Picks the source, reads its versions and fetches one. */
	chooseHelmChart: (item) => ({ source: string(item.source), chart: string(item.chart), version: string(item.version) }),
	expectHelmChart: (item) => ({ chart: string(item.chart), digest: string(item.digest) }),
	/** Fills the named fields only. `revision` is the one to roll back to. */
	fillHelmOperation: (item) => withOptional({}, {
		release: item.release === undefined ? undefined : string(item.release),
		namespace: item.namespace === undefined ? undefined : string(item.namespace),
		values: item.values === undefined ? undefined : string(item.values),
		revision: item.revision === undefined ? undefined : count(item.revision),
	}),
	reviewHelmOperation: (item) => ({ label: string(item.label) }),
	expectHelmReview: (item) => ({ title: string(item.title), context: string(item.context), effect: string(item.effect) }),
	/** Every line under one heading of the review, in order. A labelled value reads `Label: value`. */
	expectHelmReviewSection: (item) => ({ section: string(item.section), lines: strings(item.lines, false) }),
	/** One of the notices above the sections of the review. */
	expectHelmNotice: (item) => ({ text: string(item.text) }),
	/** What a hook of the review does with its object, below its line. */
	expectHelmHookEffect: (item) => ({ text: string(item.text) }),
	/** Unfolds the unchanged objects of a long list. Their lines then follow the changes. */
	showHelmUnchanged: (item) => ({ label: string(item.label) }),
	/** What the chart's schema refuses, at the Values field of the form. */
	expectHelmValuesProblem: (item) => ({ text: string(item.text) }),
	/** The review found a reason that nothing can be confirmed, and offers no confirmation. */
	expectHelmReviewBlocked: (item) => ({ text: string(item.text) }),
	/** The confirmation was refused. */
	expectHelmReviewError: (item) => ({ text: string(item.text) }),
	/** Goes from the review back to the form, which keeps its input. */
	changeHelmOperation: noPayload,
	confirmHelmOperation: (item) => ({ label: string(item.label) }),
	expectHelmRun: (item) => ({ status: string(item.status), message: string(item.message) }),
	expectHelmRunSection: (item) => ({ section: string(item.section), lines: strings(item.lines, false) }),
	stopHelmRun: noPayload,
} satisfies StepParsers;
