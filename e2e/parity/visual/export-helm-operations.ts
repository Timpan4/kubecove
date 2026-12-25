import type { HelmOperationIntent, HelmOperationPreview, HelmOperationRun, HelmOperationState, HelmOperationTarget } from "../../../src/lib/helm-operations-types";
import { isAppError } from "../../../src/lib/tauri";
import { helmReleasesFor } from "../../../src/lib/tauri-dev-mock-gitops-data";
import {
	configureHelmOperations,
	fetchHelmChartMock,
	helmOperationPreviewMock,
	helmOperationsHandlers,
	helmOperationStateMock,
	startHelmOperationMock,
} from "../../../src/lib/tauri-dev-mock-helm-operations";
import { REGISTRY, REPOSITORY, VERSIONS } from "../../../src/lib/tauri-dev-mock-helm-operations-data";
import type { AppError } from "../../../src/lib/types";

/** A release that no list shows, for the first install. */
const NEW_RELEASE = { namespace: "operations", name: "scheduler" };
const CONDITIONS = ["base", "pending", "abandoned", "denied", "engine-missing"] as const;
const SCRIPTS = ["hook-fails", "lost-answer"] as const;

interface Review {
	/** Set when the review needs another state of the release than `base`. */
	condition?: "abandoned";
	chartDigest?: string;
	toRevision?: number;
	preview: HelmOperationPreview;
	/** The same review with values that the schema refuses. */
	invalid?: HelmOperationPreview;
	/** Absent when the review is blocked. */
	runs?: { running: HelmOperationRun; completed: HelmOperationRun; stopped: HelmOperationRun; hookFails: HelmOperationRun; lostAnswer: HelmOperationRun };
	changed?: AppError;
}

function refusal(act: () => void): AppError {
	try {
		act();
	} catch (error) {
		if (isAppError(error)) return error;
		throw error;
	}
	throw new Error("The Helm mock did not refuse a changed release");
}

function exportReview(target: HelmOperationTarget, intent: HelmOperationIntent, condition?: "abandoned"): Review {
	const review = () => {
		configureHelmOperations(condition ?? "base");
		if ("chartDigest" in intent) {
			helmOperationsHandlers.approve_helm_chart_source({ request: REPOSITORY });
			for (const { version } of VERSIONS) fetchHelmChartMock({ sourceId: REPOSITORY.id, chart: "kubecove-operations", version });
		}
		return () => helmOperationPreviewMock({ target, intent });
	};
	const preview = review()();
	const exported: Review = {
		...(condition && { condition }),
		...("chartDigest" in intent && { chartDigest: intent.chartDigest }),
		...(intent.operation === "rollback" && { toRevision: intent.toRevision }),
		preview,
	};
	if ("chartDigest" in intent) {
		const again = review();
		configureHelmOperations("schema-invalid");
		exported.invalid = again();
	}
	if (!preview.reviewId) return exported;
	const start = () => startHelmOperationMock(review()().reviewId);
	const [hookFails, lostAnswer] = SCRIPTS.map((script) => {
		const { reviewId } = review()();
		configureHelmOperations(script);
		return startHelmOperationMock(reviewId);
	});
	const { reviewId } = review()();
	configureHelmOperations("run-holds");
	const running = startHelmOperationMock(reviewId);
	const stopped = helmOperationsHandlers.stop_helm_operation_run({ request: { runId: running.runId } });
	exported.runs = { running, completed: start(), stopped, hookFails, lostAnswer };
	exported.changed = refusal(() => {
		const { reviewId: changed } = review()();
		configureHelmOperations("changed-after-review");
		startHelmOperationMock(changed);
	});
	return exported;
}

function intents(state: HelmOperationState, digests: string[]): HelmOperationIntent[] {
	const expectedRevision = state.currentRevision;
	if (expectedRevision === undefined) return digests.map((chartDigest) => ({ operation: "install", chartDigest, valuesYaml: "", createNamespace: false }));
	return [
		...digests.map((chartDigest): HelmOperationIntent => ({ operation: "upgrade", chartDigest, valuesYaml: "", valuesMode: "merge", expectedRevision })),
		...state.revisions.slice(1).map(({ revision }): HelmOperationIntent => ({ operation: "rollback", toRevision: revision, expectedRevision })),
		{ operation: "uninstall", expectedRevision, keepHistory: false },
	];
}

/** Every state, chart, review and run of the mock releases, for the GPUI fixture to replay. */
export function exportHelmOperations(clusterContext: string) {
	try {
		configureHelmOperations("base");
		helmOperationsHandlers.approve_helm_chart_source({ request: REPOSITORY });
		const charts = VERSIONS.map(({ version }) => fetchHelmChartMock({ sourceId: REPOSITORY.id, chart: "kubecove-operations", version }));
		const search = helmOperationsHandlers.search_helm_charts({ request: { sourceId: REPOSITORY.id } });
		const targets: HelmOperationTarget[] = [...helmReleasesFor(clusterContext), NEW_RELEASE]
			.map(({ namespace, name }) => ({ clusterContext, namespace, name }));
		const states = CONDITIONS.flatMap((condition) => {
			configureHelmOperations(condition);
			return targets.map((target) => ({ condition, state: helmOperationStateMock(target) }));
		});
		const reviews = targets.flatMap((target) => {
			configureHelmOperations("base");
			return intents(helmOperationStateMock(target), charts.map((chart) => chart.digest)).flatMap((intent) => [
				exportReview(target, intent),
				...(intent.operation === "rollback" ? [exportReview(target, intent, "abandoned")] : []),
			]);
		});
		return { sources: [REPOSITORY, REGISTRY], charts, versions: VERSIONS, search, states, reviews };
	} finally {
		configureHelmOperations("base");
	}
}
