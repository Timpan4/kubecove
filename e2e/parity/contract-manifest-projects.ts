import type { JsonObject } from "../../src/lib/types";
import { MANIFEST_PROJECT_STATES } from "../../src/lib/tauri-dev-mock-manifest-projects";
import { boolean, count, noPayload, oneOf, plainString, string, strings, type StepParsers, withOptional } from "./contract-values";

const reason = (item: JsonObject) => ({ reason: item.reason === undefined ? undefined : string(item.reason) });
const PARTS = ["Local", "Admission", "Live"] as const;
const PART_STATES = ["available", "notFound", "denied", "refused", "withheld", "unavailable"] as const;
const FILES_NOTICES = ["changed", "unchanged", "failed"] as const;
const DECISIONS = ["decided", "ambiguous", "unknown"] as const;
const ROUTES = ["Edit local draft", "Open source", "Change live object"] as const;

/** Parity steps. Offline manifest projects and Kustomize rendering (ADR 0047). */
export const manifestProjectsSteps = {
	/** Scripts the project's problems, the owner and the cluster answers. */
	configureManifestProjects: (item) => ({ state: oneOf(MANIFEST_PROJECT_STATES, item.state, "a manifest project state") }),
	/** Opens the sample project from the empty Manifests page. */
	openManifestProject: noPayload,
	closeManifestProject: (item) => ({ discard: boolean(item.discard) }),
	/** `path` is the entry's directory. The plain manifests have an empty one. */
	selectManifestEntry: (item) => ({ path: plainString(item.path) }),
	/** All row names in order, below the line that says that the cluster checked nothing. */
	expectManifestObjects: (item) => ({ objects: strings(item.objects, true) }),
	expectManifestDiagnostic: (item) => ({ code: string(item.code), path: string(item.path), line: count(item.line) }),
	checkManifestSchemas: noPayload,
	expectManifestSchemas: (item) => ({ text: string(item.text) }),
	/** Presses a `path:line` of a diagnostic or an object. */
	openManifestOrigin: (item) => ({ path: string(item.path), line: count(item.line) }),
	/** The open file and its marked line. */
	expectManifestSource: (item) => ({ path: string(item.path), line: count(item.line) }),
	/** Opens the file and expects every reader of it. */
	expectManifestReaders: (item) => ({ path: string(item.path), readers: strings(item.readers, false) }),
	editManifestSource: (item) => ({ path: string(item.path), text: string(item.text) }),
	expectManifestDraft: (item) => ({ path: string(item.path), text: string(item.text) }),
	previewManifestDraft: noPayload,
	/** Opens a file from the tree. Likely secret values are hidden again. */
	openManifestFile: (item) => ({ path: string(item.path) }),
	/** One line of the open file, without its indentation. Text that is not editable says that its values are hidden. `without` must not show. */
	expectManifestText: (item) => withOptional(
		{ path: string(item.path), text: string(item.text), editable: boolean(item.editable) },
		{ without: item.without === undefined ? undefined : string(item.without) },
	),
	/** Presses Show values and edit. */
	showManifestValues: noPayload,
	/** Changes a file on disk, outside KubeCove. */
	changeManifestFile: (item) => ({ path: string(item.path), text: string(item.text) }),
	/** From now on a file on disk cannot be read. */
	loseManifestFile: (item) => ({ path: string(item.path) }),
	/** Presses Reload files. A browser asks for the same folder again. */
	reloadManifestFiles: noPayload,
	/** What the last read of the files found, with the name of a file in it. */
	expectManifestFilesNotice: (item) => withOptional(
		{ state: oneOf(FILES_NOTICES, item.state, "a files notice") },
		{ path: item.path === undefined ? undefined : string(item.path) },
	),
	/** `path` is an entry's directory or a values file. */
	compareManifestEntry: (item) => ({ path: plainString(item.path) }),
	expectManifestComparison: (item) => ({ rows: strings(item.rows, true) }),
	compareManifestWithCluster: (item) => ({ kind: string(item.kind), name: string(item.name) }),
	expectManifestPart: (item) => withOptional(
		{ part: oneOf(PARTS, item.part, "a comparison part"), state: oneOf(PART_STATES, item.state, "a part state") },
		reason(item),
	),
	expectManifestVerdict: (item) => ({ text: string(item.text) }),
	expectManifestPlan: (item) => withOptional({ enabled: boolean(item.enabled) }, reason(item)),
	reviewManifestPlan: noPayload,
	/** The shared Plan review is open. Its content belongs to the Plan scenarios. */
	expectManifestPlanReview: noPayload,
	expectNoManifestPlanReview: noPayload,
	/** Presses Change source on the open resource. */
	openManifestOwner: noPayload,
	closeManifestOwner: noPayload,
	expectManifestOwner: (item) => ({ decision: oneOf(DECISIONS, item.decision, "an owner decision"), count: count(item.count) }),
	/** One named candidate with at least one piece of evidence. */
	expectManifestCandidate: (item) => ({ name: string(item.name) }),
	expectManifestRoute: (item) => withOptional(
		{ route: oneOf(ROUTES, item.route, "an edit route"), enabled: boolean(item.enabled) },
		reason(item),
	),
	openManifestRoute: (item) => ({ route: oneOf(ROUTES, item.route, "an edit route") }),
} satisfies StepParsers;
