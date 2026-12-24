import type { FluxOperationKind, FluxOperationPreview, FluxOperationResult, FluxOperationState, FluxOperationTarget } from "../../../src/lib/flux-operations-types";
import type { RecoveryReport, RecoverySnapshot } from "../../../src/lib/recovery-types";
import { isAppError } from "../../../src/lib/tauri";
import {
	configureFluxOperations,
	executeFluxOperationMock,
	type FluxOperationMockState,
	fluxOperationPreviewMock,
	fluxOperationStateMock,
	fluxOperationUid,
	fluxRecoveryReportMock,
	fluxRecoverySnapshotMock,
} from "../../../src/lib/tauri-dev-mock-flux-operations";
import type { AppError, FluxResourceSummary } from "../../../src/lib/types";

/** What the client reads back from one submission, by what the controller did with it. */
interface Reports {
	offline: RecoveryReport;
	handled: RecoveryReport;
	superseded: RecoveryReport;
	lost: RecoveryReport;
}

interface Operation {
	suspended: boolean;
	preview: FluxOperationPreview;
	changed: AppError;
	refused: AppError;
	reports: Reports;
}

interface FluxObject {
	active: FluxOperationState;
	suspended: FluxOperationState;
	denied: FluxOperationState;
	snapshot?: RecoverySnapshot;
	operations: Operation[];
}

function stateIn(state: FluxOperationMockState, target: FluxOperationTarget): FluxOperationState {
	configureFluxOperations(state);
	return fluxOperationStateMock(target);
}

function exportOperation(target: FluxOperationTarget, operation: FluxOperationKind, suspended: boolean, snapshot: RecoverySnapshot) {
	/** A new object with a new review of the operation. */
	const review = (): FluxOperationPreview => {
		configureFluxOperations(suspended ? "suspended" : "active");
		return fluxOperationPreviewMock({ target, operation });
	};
	const submit = (before?: FluxOperationMockState): FluxOperationResult => {
		const { reviewId } = review();
		if (before) configureFluxOperations(before);
		return executeFluxOperationMock(reviewId);
	};
	const refusal = (state: FluxOperationMockState): AppError => {
		try {
			submit(state);
		} catch (error) {
			if (!isAppError(error)) throw error;
			return error;
		}
		throw new Error(`The Flux mock did not refuse ${operation} after ${state}`);
	};
	const report = ({ observation, submittedAt }: FluxOperationResult): RecoveryReport =>
		fluxRecoveryReportMock(target.clusterContext, { ...observation, submittedAt, snapshot });

	const accepted = submit();
	const offline = report(accepted);
	configureFluxOperations("handled");
	const handled = report(accepted);
	configureFluxOperations("superseded");
	const superseded = report(accepted);
	const unconfirmed = submit("lost-answer");
	const lost = report(unconfirmed);
	const exported: Operation = {
		suspended,
		preview: review(),
		changed: refusal("changed-after-review"),
		refused: refusal("denied-after-review"),
		reports: { offline, handled, superseded, lost },
	};
	return { exported, accepted, unconfirmed };
}

/** Every state, review, refusal, answer and report of the mock Flux objects, for the GPUI fixture to replay. */
export function exportFluxOperations(clusterContext: string, rows: FluxResourceSummary[]) {
	const objects: FluxObject[] = [];
	let accepted: FluxOperationResult | undefined;
	let unconfirmed: FluxOperationResult | undefined;
	try {
		for (const { name, namespace, resourceKind: { apiVersion, kind } } of rows) {
			if (!namespace) continue;
			const target: FluxOperationTarget = { clusterContext, apiVersion, kind, namespace, name, uid: fluxOperationUid(kind, name) };
			const active = stateIn("active", target);
			const suspended = stateIn("suspended", target);
			const object: FluxObject = { active, suspended, denied: stateIn("denied", target), operations: [] };
			objects.push(object);
			if (active.unsupportedReason) continue;
			const { clusterContext: _, ...recoveryTarget } = target;
			const snapshot = fluxRecoverySnapshotMock(clusterContext, recoveryTarget);
			object.snapshot = snapshot;
			for (const state of [active, suspended]) {
				for (const { operation, available } of state.operations) {
					if (!available) continue;
					const result = exportOperation(target, operation, state.suspended, snapshot);
					object.operations.push(result.exported);
					accepted ??= result.accepted;
					unconfirmed ??= result.unconfirmed;
				}
			}
		}
	} finally {
		configureFluxOperations("base");
	}
	return { objects, accepted, unconfirmed };
}
