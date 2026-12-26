/** Mirrors `rust/crates/models/src/manifest_projects.rs`: offline manifest projects (ADR 0047). Nothing here says that a cluster would accept an object. */
import type { PlanInputFile, PlanItemOrigin, PlanObjectRef, PlanSelectedObject } from "./plans-types";
import type { YamlEncoding } from "./yaml-types";

export const MANIFEST_PROJECT_MAX_BYTES = 1_572_864;
export const MANIFEST_PROJECT_MAX_FILE_BYTES = 524_288;
export const MANIFEST_PROJECT_MAX_FILES = 400;

export interface ManifestProjectRequest {
	files: PlanInputFile[];
	/** One of the project's entries. Absent picks the first entry of the result. */
	entry?: ManifestEntryRef;
	/** Checks objects against known schemas. The check can download a schema that is not cached, so it only runs when the user asks for it. */
	checkSchemas?: boolean;
	yamlEncoding?: YamlEncoding;
}

export type ManifestEntryKind =
	/** Every plain manifest that no Kustomize entry or chart owns. */
	| "manifests"
	/** A directory with a `kustomization.yaml`. */
	| "kustomize"
	/** A directory with a `Chart.yaml`. Its templates are not rendered here. */
	| "helmChart";

/** `path` is a directory with `/`, or empty for the project root. */
export interface ManifestEntryRef {
	kind: ManifestEntryKind;
	path: string;
}

export interface ManifestProjectEntry extends ManifestEntryRef {
	/** The directory name, the chart name, or `Manifests`. */
	label: string;
	/** Another entry already builds on this one, such as the base of an overlay. */
	usedByEntry: boolean;
	fileCount: number;
}

export type ManifestFileRole =
	| "manifest"
	| "kustomization"
	| "helmChart"
	| "helmTemplate"
	| "helmValues"
	/** Named by a kustomization, such as a patch or a generator source. */
	| "kustomizeInput"
	/** Not used by anything `KubeCove` knows. */
	| "other";

/** Something in the project that reads a file. Shared values and bases have several. */
export type ManifestFileUse =
	| { type: "entry"; entry: ManifestEntryRef }
	/** A Flux `HelmRelease` or Argo CD Application in the project that names the file. */
	| { type: "object"; object: PlanObjectRef };

export interface ManifestProjectFile {
	path: string;
	role: ManifestFileRole;
	bytes: number;
	usedBy: ManifestFileUse[];
}

export type ManifestReferenceState =
	| "resolved"
	/** The project does not contain the path. */
	| "missing"
	/** It leaves the project, is remote, or needs an unsupported feature. */
	| "refused";

/** One reference in a file, such as a Kustomize resource or a chart's values file. */
export interface ManifestReference {
	from: PlanItemOrigin;
	/** The field that names it, such as `resources` or `spec.chart.spec.valuesFiles`. */
	field: string;
	/** The reference as the file writes it. */
	target: string;
	state: ManifestReferenceState;
	reason?: string;
}

export type ManifestDiagnosticSeverity =
	/** The entry cannot be applied as it is. */
	| "error"
	| "warning"
	| "info";

export type ManifestDiagnosticCode =
	| "yamlError"
	/** `apiVersion`, `kind` or `metadata.name` is missing. */
	| "identityMissing"
	| "duplicateIdentity"
	| "missingReference"
	/** A path that leaves the project root. */
	| "referenceOutsideProject"
	/** A kustomization includes itself. */
	| "referenceCycle"
	| "unsupportedKustomizeFeature"
	| "remoteBaseRefused"
	| "invalidKustomization"
	/** A patch or replacement matched no object, or could not be applied. */
	| "patchFailed"
	| "schemaUnknown"
	| "schemaViolation"
	/** Chart templates are not rendered in this view. */
	| "helmNotRendered"
	/** A field that the API server owns, such as `status`. */
	| "serverOwnedField"
	/** `KubeCove` withholds the values of a Secret, so the object is not complete. */
	| "secretWithheld"
	| "limitExceeded";

export interface ManifestDiagnostic {
	severity: ManifestDiagnosticSeverity;
	code: ManifestDiagnosticCode;
	/** A plain sentence. It never quotes file content. */
	message: string;
	/** Absent when no single file causes it. */
	origin?: PlanItemOrigin;
	fieldPath?: string;
	object?: PlanObjectRef;
}

export interface ManifestProjectObject {
	object: PlanObjectRef;
	origin: PlanItemOrigin;
	/** Secret values read as `REDACTED`. */
	yaml: string;
	redacted: boolean;
}

export type ManifestSchemaState =
	| "notRequested"
	/** Every object had a known schema. */
	| "checked"
	/** Some objects had no known schema. The diagnostics name them. */
	| "partial"
	/** The checker or its schemas could not be used. */
	| "unavailable";

export interface ManifestSchemaCheck {
	state: ManifestSchemaState;
	reason?: string;
}

export interface ManifestProjectInspection {
	/** SHA-256 over the sorted files. */
	inputDigest: string;
	/** Overlays first, then other entries by path. */
	entries: ManifestProjectEntry[];
	/** The entry that `objects` belongs to. Absent when the project has none. */
	selected?: ManifestEntryRef;
	files: ManifestProjectFile[];
	references: ManifestReference[];
	/** Errors first. */
	diagnostics: ManifestDiagnostic[];
	/** In render order. */
	objects: ManifestProjectObject[];
	/** False when an error left objects out of `objects`. */
	complete: boolean;
	schemas: ManifestSchemaCheck;
}

/** One side of an offline comparison. */
export type ManifestCompareSource =
	/** The objects an entry renders. */
	| { type: "entry"; entry: ManifestEntryRef }
	/** The values in one Helm values file. */
	| { type: "values"; path: string };

/** Both sides have the same type. */
export interface ManifestCompareRequest {
	files: PlanInputFile[];
	left: ManifestCompareSource;
	right: ManifestCompareSource;
	yamlEncoding?: YamlEncoding;
}

export type ManifestChange =
	/** Only on the right. */
	| "added"
	/** Only on the left. */
	| "removed"
	| "changed"
	/** A value was withheld on either side, so nothing says that the two are equal. */
	| "notCompared"
	| "unchanged";

/** Values are compact JSON. An absent side has no value there. When a value and a map or a list replace each other, the value and each field of the map or list are changes of their own. */
export interface ManifestFieldChange {
	/** Such as `spec.template.spec.containers[name=api].image`. */
	path: string;
	left?: string;
	right?: string;
	/** The values differ and are withheld. */
	redacted: boolean;
}

export interface ManifestObjectChange {
	object: PlanObjectRef;
	change: ManifestChange;
	left?: ManifestProjectObject;
	right?: ManifestProjectObject;
	/** For `notCompared`, only the differences that are known. */
	fields: ManifestFieldChange[];
	/** Set only when `change` is `notCompared`. */
	reason?: string;
}

export interface ManifestComparison {
	/** Changed objects first. Empty for values. */
	objects: ManifestObjectChange[];
	/** Empty for entries. */
	values: ManifestFieldChange[];
	/** Errors from either side. A missing object can come from one of them. */
	diagnostics: ManifestDiagnostic[];
	/** Absent when both sides are complete. Withheld Helm values are named here. */
	partialReason?: string;
}

export interface ManifestOwnerRequest {
	clusterContext: string;
	object: PlanSelectedObject;
	/** The field the user wants to change, such as `spec.template.spec.containers[name=api].image`. */
	field?: string;
	/** The open project, if any. It can hold the durable source. */
	files?: PlanInputFile[];
	kubeconfigEnvVar?: string;
}

export type ManifestOwnerKind =
	| "standaloneManifest"
	/** A value of a Helm release that no `GitOps` controller owns. */
	| "helmValue"
	| "kustomizeOverlay"
	/** The source of an Argo CD Application. A chart it renders has no Helm release. */
	| "argoSource"
	/** The source of a Flux Kustomization, or the chart and values of a Flux `HelmRelease`. */
	| "fluxSource";

export type ManifestOwnerDecision =
	/** Exactly one candidate fits all evidence. */
	| "decided"
	/** Several candidates fit, or several sources name the same path. Nothing is chosen. */
	| "ambiguous"
	/** No evidence names a source. */
	| "unknown";

export type ManifestEvidenceBasis =
	/** A label, annotation or owner reference of the live object. */
	| "liveMetadata"
	/** `metadata.managedFields` names the last writer of the field. */
	| "fieldManager"
	/** A file of the open project. */
	| "projectFile";

export interface ManifestOwnerEvidence {
	basis: ManifestEvidenceBasis;
	/** A plain sentence. */
	detail: string;
	/** Such as `metadata.labels["helm.toolkit.fluxcd.io/name"]`. */
	field?: string;
	origin?: PlanItemOrigin;
}

export interface ManifestOwnerCandidate {
	kind: ManifestOwnerKind;
	/** The Application, Kustomization or `HelmRelease`. A plain Helm release has only `release`. */
	controller?: PlanObjectRef;
	/** `namespace/name` of the Helm release. */
	release?: string;
	/** The project file and line to edit, when the open project holds it. */
	source?: PlanItemOrigin;
	evidence: ManifestOwnerEvidence[];
}

export type ManifestEditRouteKind =
	/** Edit the project file and preview it. Nothing is written to the cluster. */
	| "localDraft"
	/** A reviewed change of the live object. */
	| "liveChange"
	/** Open the Application, Kustomization, `HelmRelease` or Helm release. */
	| "owningSource";

export interface ManifestEditRoute {
	kind: ManifestEditRouteKind;
	available: boolean;
	/** Why it is not available, or what happens to the change, such as a controller undoing it. */
	reason?: string;
	source?: PlanItemOrigin;
	target?: PlanObjectRef;
}

export interface ManifestOwnership {
	object: PlanSelectedObject;
	field?: string;
	decision: ManifestOwnerDecision;
	/** One when decided, all competing ones when ambiguous. */
	candidates: ManifestOwnerCandidate[];
	/** Always the three routes, in the order to offer them. */
	routes: ManifestEditRoute[];
	/** What could not be read or matched. */
	gaps: string[];
}

/** Compares one rendered object with the API server's dry run and the live object. Nothing is written. */
export interface ManifestLiveComparisonRequest {
	clusterContext: string;
	files: PlanInputFile[];
	entry: ManifestEntryRef;
	/** As the inspection lists it. */
	object: PlanObjectRef;
	/** Used when a namespaced object names none. */
	defaultNamespace?: string;
	yamlEncoding?: YamlEncoding;
	kubeconfigEnvVar?: string;
}

export type ManifestPartState =
	| "available"
	/** The live object does not exist. */
	| "notFound"
	/** Kubernetes denied the request. */
	| "denied"
	/** Admission or validation refused the dry run. */
	| "refused"
	/** Not compared by design: a Secret, or an object with a withheld value. */
	| "withheld"
	/** It could not be read. It says nothing about the object. */
	| "unavailable";

export interface ManifestPart {
	state: ManifestPartState;
	/** Set only when `state` is `available`. */
	yaml?: string;
	/** Set whenever `state` is not `available`. */
	reason?: string;
}

/** An absent value means the part does not have the field, or that the part is not available. */
export interface ManifestPartField {
	path: string;
	local?: string;
	admission?: string;
	live?: string;
}

export interface ManifestLiveComparison {
	clusterContext: string;
	object: PlanObjectRef;
	origin: PlanItemOrigin;
	local: ManifestPart;
	/** What the API server returned for a dry run. It says nothing about a later apply. */
	admission: ManifestPart;
	live: ManifestPart;
	/** Fields where the available parts differ. Defaults the server adds have no `local`. */
	fields: ManifestPartField[];
}

/** Files read below a root the user picked on the desktop. The path of the root is not included. */
export interface ManifestProjectFiles {
	/** The name of the picked directory or file. */
	label: string;
	files: PlanInputFile[];
	/** Paths that were left out, and why. */
	skipped: ManifestSkippedFile[];
}

export interface ManifestSkippedFile {
	path: string;
	reason: string;
}
