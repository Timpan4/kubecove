import type {
	ManifestCompareSource,
	ManifestComparison,
	ManifestEntryRef,
	ManifestLiveComparison,
	ManifestOwnership,
	ManifestProjectInspection,
} from "../../../src/lib/manifest-projects-types";
import type { PlanObjectRef } from "../../../src/lib/plans-types";
import {
	compareManifestEntriesMock,
	compareManifestWithLiveMock,
	configureManifestProjects,
	inspectManifestProjectMock,
	MANIFEST_PROJECT_STATES,
	type ManifestProjectMockState,
	mockPickedProject,
	resolveManifestOwnerMock,
} from "../../../src/lib/tauri-dev-mock-manifest-projects";
import type { AppError } from "../../../src/lib/types";
import { isAppError } from "../../../src/lib/tauri";

interface State {
	state: ManifestProjectMockState;
	/** One inspection per entry, without and with the schema check. */
	inspections: { entry: ManifestEntryRef; checkSchemas: boolean; result: ManifestProjectInspection }[];
	comparisons: { left: ManifestCompareSource; right: ManifestCompareSource; result: ManifestComparison }[];
	/** `object` and `field` are replaced by those of the request. */
	owner: ManifestOwnership | null;
	ownerWithoutProject: ManifestOwnership | null;
	ownerError: AppError | null;
	live: { entry: ManifestEntryRef; object: PlanObjectRef; result: ManifestLiveComparison }[];
}

const entrySource = (path: string): ManifestCompareSource => ({ type: "entry", entry: { kind: "kustomize", path } });
const OVERLAYS = [entrySource("overlays/staging"), entrySource("overlays/production")] as const;
const BASE = entrySource("base");
const VALUES = [{ type: "values", path: "charts/checkout/values.yaml" }, { type: "values", path: "charts/checkout/values-shared.yaml" }] as const;
const OWNED = { apiVersion: "apps/v1", kind: "Deployment", namespace: "payments", name: "payments-api", uid: "mock-uid-payments-api" };

function exportState(state: ManifestProjectMockState, clusterContext: string): State {
	configureManifestProjects(state);
	const { files } = mockPickedProject;
	const inspections: State["inspections"] = [];
	const live: State["live"] = [];
	for (const { kind, path } of inspectManifestProjectMock({ files }).entries) {
		const entry = { kind, path };
		for (const checkSchemas of [false, true]) {
			inspections.push({ entry, checkSchemas, result: inspectManifestProjectMock({ files, entry, checkSchemas }) });
		}
		for (const { object } of inspectManifestProjectMock({ files, entry }).objects) {
			live.push({ entry, object, result: compareManifestWithLiveMock({ clusterContext, files, entry, object }) });
		}
	}
	const pairs: (readonly [ManifestCompareSource, ManifestCompareSource])[] = [OVERLAYS, [OVERLAYS[1], OVERLAYS[0]], [BASE, OVERLAYS[0]], [BASE, OVERLAYS[1]], VALUES, [VALUES[1], VALUES[0]]];
	let owner: ManifestOwnership | null = null;
	let ownerWithoutProject: ManifestOwnership | null = null;
	let ownerError: AppError | null = null;
	try {
		owner = resolveManifestOwnerMock({ clusterContext, object: OWNED, files });
		ownerWithoutProject = resolveManifestOwnerMock({ clusterContext, object: OWNED });
	} catch (error) {
		if (!isAppError(error)) throw error;
		ownerError = error;
	}
	return { state, inspections, comparisons: pairs.map(([left, right]) => ({ left, right, result: compareManifestEntriesMock({ files, left, right }) })), owner, ownerWithoutProject, ownerError, live };
}

/** Fixture for the GPUI driver. Offline manifest projects and Kustomize rendering (ADR 0047). */
export function exportManifestProjects(clusterContext: string) {
	try {
		return { picked: mockPickedProject, states: MANIFEST_PROJECT_STATES.map((state) => exportState(state, clusterContext)) };
	} finally {
		configureManifestProjects("base");
	}
}
