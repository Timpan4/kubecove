import type {
	ManifestCompareRequest,
	ManifestComparison,
	ManifestEditRoute,
	ManifestEntryRef,
	ManifestFieldChange,
	ManifestLiveComparison,
	ManifestLiveComparisonRequest,
	ManifestObjectChange,
	ManifestOwnerCandidate,
	ManifestOwnerRequest,
	ManifestOwnership,
	ManifestPart,
	ManifestProjectEntry,
	ManifestProjectFile,
	ManifestProjectInspection,
	ManifestProjectObject,
	ManifestProjectRequest,
	ManifestSchemaCheck,
} from "./manifest-projects-types";
import { mockProjectFiles, mockProjectObjects, mockProjectProblems, mockSchemaProblems } from "./tauri-dev-mock-manifest-project-data";

// Offline manifest projects (ADR 0047). Answers follow the entry and the scripted state, not the
// content of the files, except that a project without files has no entries.

export const MANIFEST_PROJECT_STATES = [
	"base",
	/** The files have every kind of problem, and some objects are missing. */
	"problems",
	"schemas-unavailable",
	"owner-standalone",
	"owner-helm",
	"owner-kustomize",
	"owner-argo",
	"owner-flux",
	"owner-ambiguous",
	"owner-unknown",
	"admission-refused",
	"admission-denied",
	"live-missing",
	"cluster-unavailable",
] as const;
export type ManifestProjectMockState = (typeof MANIFEST_PROJECT_STATES)[number];

let state: ManifestProjectMockState = "base";
export function configureManifestProjects(next: ManifestProjectMockState): void {
	state = next;
}

const kustomize = (path: string): ManifestEntryRef => ({ kind: "kustomize", path });
const entry = (ref: ManifestEntryRef, label: string, fileCount: number, usedByEntry = false): ManifestProjectEntry => ({ ...ref, label, usedByEntry, fileCount });
const ENTRIES = [
	entry(kustomize("overlays/production"), "production", 6),
	entry(kustomize("overlays/staging"), "staging", 6),
	entry(kustomize("base"), "base", 3, true),
	entry({ kind: "helmChart", path: "charts/checkout" }, "checkout", 4),
	entry({ kind: "manifests", path: "" }, "Manifests", 2),
];
const OVERLAYS = ["overlays/production", "overlays/staging"].map((path) => ({ type: "entry" as const, entry: kustomize(path) }));
const SHARED = [
	{ apiVersion: "argoproj.io/v1alpha1", kind: "Application", namespace: "argocd", name: "checkout" },
	{ apiVersion: "helm.toolkit.fluxcd.io/v2", kind: "HelmRelease", namespace: "flux-system", name: "checkout" },
].map((object) => ({ type: "object" as const, object }));

function fileRow({ path, content }: { path: string; content: string }): ManifestProjectFile {
	const row = (role: ManifestProjectFile["role"], usedBy: ManifestProjectFile["usedBy"] = []) => ({ path, role, bytes: content.length, usedBy });
	const chart = { type: "entry" as const, entry: { kind: "helmChart" as const, path: "charts/checkout" } };
	if (path.endsWith("kustomization.yaml")) return row("kustomization", path.startsWith("base/") ? OVERLAYS : []);
	if (path.startsWith("base/")) return row("manifest", OVERLAYS);
	if (path.startsWith("overlays/")) return row(path.endsWith("replicas.yaml") ? "kustomizeInput" : "manifest", [{ type: "entry", entry: kustomize(path.slice(0, path.lastIndexOf("/"))) }]);
	if (path.endsWith("Chart.yaml")) return row("helmChart", [chart]);
	if (path.includes("/templates/")) return row("helmTemplate", [chart]);
	if (path.endsWith("values-shared.yaml")) return row("helmValues", SHARED);
	if (path.endsWith("values.yaml")) return row("helmValues", [chart]);
	if (path.startsWith("apps/")) return row("manifest", [{ type: "entry", entry: { kind: "manifests", path: "" } }]);
	return row("other");
}

function schemaCheck(requested: boolean | undefined): ManifestSchemaCheck {
	if (!requested) return { state: "notRequested" };
	if (state === "schemas-unavailable") return { state: "unavailable", reason: "The schema checker is not part of this installation." };
	return { state: "partial", reason: "1 object has no known schema." };
}

export function inspectManifestProjectMock({ files, entry: wanted, checkSchemas }: ManifestProjectRequest): ManifestProjectInspection {
	const schemas = schemaCheck(checkSchemas);
	if (files.length === 0) return { inputDigest: "e3b0c442".repeat(8), entries: [], files: [], references: [], diagnostics: [], objects: [], complete: true, schemas };
	const known = ENTRIES.find((candidate) => !wanted || (candidate.kind === wanted.kind && candidate.path === wanted.path));
	if (!known) throw { kind: "validation", message: "This project has no such entry." };
	const problems = state === "problems";
	const chart = known.kind === "helmChart";
	const objects = chart ? [] : (mockProjectObjects.get(known.path) ?? []);
	return {
		inputDigest: "5d1f0c7a".repeat(8),
		entries: ENTRIES,
		selected: { kind: known.kind, path: known.path },
		files: files.map(fileRow),
		references: [
			{ from: { path: "overlays/production/kustomization.yaml", line: 3 }, field: "resources", target: "../../base", state: "resolved" },
			{ from: { path: "apps/checkout-release.yaml", line: 11 }, field: "spec.chart.spec.valuesFiles", target: "charts/checkout/values-shared.yaml", state: "resolved" },
			...(problems ? [
				{ from: { path: "overlays/production/kustomization.yaml", line: 4 }, field: "resources", target: "config.yaml", state: "missing" as const, reason: "config.yaml is not in this project." },
				{ from: { path: "overlays/production/kustomization.yaml", line: 5 }, field: "resources", target: "https://github.com/example/base", state: "refused" as const, reason: "This resource is remote. KubeCove does not fetch it." },
			] : []),
		],
		diagnostics: [
			...(problems ? mockProjectProblems : []),
			...(schemas.state === "partial" ? mockSchemaProblems : []),
			...objects.filter(({ redacted }) => redacted).map(({ object, origin }) => ({ severity: "warning" as const, code: "secretWithheld" as const, message: "KubeCove withholds the values of this Secret, so the object is not complete.", origin, object })),
			...(chart ? [{ severity: "info" as const, code: "helmNotRendered" as const, message: "Chart templates are not rendered here. Preview an install to see the objects.", origin: { path: "charts/checkout/Chart.yaml", line: 1 } }] : []),
		],
		objects: problems ? objects.slice(0, 1) : objects,
		complete: !problems,
		schemas,
	};
}

const REPLICAS: ManifestFieldChange = { path: "spec.replicas", left: "1", right: "3", redacted: false };

export function compareManifestEntriesMock({ left, right }: ManifestCompareRequest): ManifestComparison {
	if (left.type !== right.type) throw { kind: "validation", message: "Compare two entries or two values files." };
	const partial = state === "problems" ? { partialReason: "One side did not render completely, so a missing object can be an error." } : {};
	const diagnostics = state === "problems" ? mockProjectProblems.slice(0, 1) : [];
	if (left.type === "values") {
		return {
			objects: [],
			values: [
				{ path: "database.password", redacted: true },
				{ path: "image.tag", left: '"1.8.4"', right: '"1.9.0"', redacted: false },
				{ path: "replicaCount", left: "1", right: "3", redacted: false },
			],
			diagnostics, ...partial,
		};
	}
	const side = (source: typeof left | typeof right) => source.type === "entry" ? (mockProjectObjects.get(source.entry.path) ?? []) : [];
	const same = (a: ManifestProjectObject, b: ManifestProjectObject) => a.object.kind === b.object.kind && a.object.name === b.object.name;
	const [before, after] = [side(left), side(right)];
	const objects = before.map((item): ManifestObjectChange => {
		const match = after.find((candidate) => same(candidate, item));
		if (!match) return { object: item.object, change: "removed", left: item, fields: [] };
		if (match.redacted || item.redacted) return { object: match.object, change: "notCompared", left: item, right: match, fields: [], reason: "KubeCove withholds a value of this object, so it cannot tell whether both sides are the same." };
		const changed = match.yaml !== item.yaml;
		return { object: match.object, change: changed ? "changed" : "unchanged", left: item, right: match, fields: changed && item.object.kind === "Deployment" ? [REPLICAS] : [] };
	});
	const added = after.filter((item) => !before.some((candidate) => same(candidate, item))).map((item): ManifestObjectChange => ({ object: item.object, change: "added", right: item, fields: [] }));
	const order = ["changed", "notCompared", "added", "removed", "unchanged"];
	return { objects: [...objects, ...added].sort((a, b) => order.indexOf(a.change) - order.indexOf(b.change)), values: [], diagnostics, ...partial };
}

const label = (key: string, detail: string) => ({ basis: "liveMetadata" as const, detail, field: `metadata.labels["${key}"]` });
const CANDIDATES = {
	standalone: { kind: "standaloneManifest", source: { path: "base/deployment.yaml", line: 6 }, evidence: [{ basis: "projectFile", detail: "base/deployment.yaml defines this object.", origin: { path: "base/deployment.yaml", line: 1 } }, { basis: "fieldManager", detail: "kubectl-client-side-apply last wrote this field." }] },
	helm: { kind: "helmValue", release: "payments/checkout", source: { path: "charts/checkout/values.yaml", line: 1 }, evidence: [{ basis: "liveMetadata", detail: "Helm release payments/checkout owns this object.", field: 'metadata.annotations["meta.helm.sh/release-name"]' }] },
	kustomize: { kind: "kustomizeOverlay", source: { path: "overlays/production/replicas.yaml", line: 6 }, evidence: [{ basis: "projectFile", detail: "Overlay overlays/production renders this object and sets this field.", origin: { path: "overlays/production/replicas.yaml", line: 6 } }] },
	argo: { kind: "argoSource", controller: { apiVersion: "argoproj.io/v1alpha1", kind: "Application", namespace: "argocd", name: "checkout" }, evidence: [{ basis: "liveMetadata", detail: "Argo CD Application checkout tracks this object.", field: 'metadata.annotations["argocd.argoproj.io/tracking-id"]' }] },
	flux: { kind: "fluxSource", controller: { apiVersion: "helm.toolkit.fluxcd.io/v2", kind: "HelmRelease", namespace: "flux-system", name: "checkout" }, release: "payments/checkout", source: { path: "charts/checkout/values-shared.yaml", line: 1 }, evidence: [label("helm.toolkit.fluxcd.io/name", "Flux HelmRelease flux-system/checkout owns this object."), { basis: "projectFile", detail: "HelmRelease flux-system/checkout names the path of charts/checkout/values-shared.yaml. The repository was not compared.", origin: { path: "charts/checkout/values-shared.yaml", line: 1 } }] },
} satisfies Record<string, ManifestOwnerCandidate>;

function candidates(): ManifestOwnerCandidate[] {
	switch (state) {
		case "owner-standalone": return [CANDIDATES.standalone];
		case "owner-helm": return [CANDIDATES.helm];
		case "owner-argo": return [CANDIDATES.argo];
		case "owner-flux": return [CANDIDATES.flux];
		case "owner-ambiguous": return [CANDIDATES.argo, CANDIDATES.flux];
		case "owner-unknown": return [];
		default: return [CANDIDATES.kustomize];
	}
}

export function resolveManifestOwnerMock({ object, field, files = [] }: ManifestOwnerRequest): ManifestOwnership {
	if (state === "cluster-unavailable") throw { kind: "network", message: "The cluster did not answer." };
	const found = candidates().flatMap((candidate): ManifestOwnerCandidate[] => {
		if (!candidate.source || files.some(({ path }) => path === candidate.source?.path)) return [candidate];
		const { source: _source, ...remote } = candidate;
		const evidence = remote.evidence.filter(({ basis }) => basis !== "projectFile");
		if (candidate.kind === "standaloneManifest" || !evidence.length) return [];
		return [{ ...remote, evidence }];
	});
	const [only] = found;
	const decided = found.length === 1 && only ? only : undefined;
	const controller = found.find((candidate) => candidate.controller)?.controller;
	const missingSource = files.length ? "The open project does not hold this source." : "Open a manifest project to look for a local source.";
	const draft: ManifestEditRoute = decided?.source
		? { kind: "localDraft", available: true, source: decided.source }
		: { kind: "localDraft", available: found.length > 1, reason: found.length > 1 ? "The draft is kept. Choose the source before you apply it." : missingSource };
	const source: ManifestEditRoute = decided?.controller
		? { kind: "owningSource", available: true, target: decided.controller }
		: { kind: "owningSource", available: false, reason: found.length > 1 ? "Several sources claim this object." : "No controller claims this object." };
	const live: ManifestEditRoute = { kind: "liveChange", available: true, ...(controller && { reason: `${controller.kind} ${controller.name} can overwrite a direct change.` }) };
	return {
		object,
		...(field && { field }),
		decision: decided ? "decided" : found.length > 1 ? "ambiguous" : "unknown",
		candidates: found,
		routes: controller ? [source, draft, live] : [draft, live, source],
		gaps: found.length === 0 ? ["The object has no label, annotation or project file that names its source."] : [],
	};
}

export function compareManifestWithLiveMock({ clusterContext, entry: wanted, object }: ManifestLiveComparisonRequest): ManifestLiveComparison {
	const local = mockProjectObjects.get(wanted.path)?.find((item) => item.object.kind === object.kind && item.object.name === object.name);
	if (!local) throw { kind: "validation", message: "This entry does not render that object." };
	const available = (yaml: string): ManifestPart => ({ state: "available", yaml });
	const missing = (part: ManifestPart["state"], reason: string): ManifestPart => ({ state: part, reason });
	const base = { clusterContext, object: local.object, origin: local.origin, local: available(local.yaml) };
	if (object.kind === "Secret") {
		const withheld = missing("withheld", "KubeCove does not compare Secret values.");
		return { ...base, admission: withheld, live: withheld, fields: [] };
	}
	const defaulted = object.kind === "Deployment" ? `${local.yaml}  revisionHistoryLimit: 10\n` : local.yaml;
	const old = defaulted.replace(/replicas: \d+/, "replicas: 2");
	const admission = state === "admission-refused" ? missing("refused", "Admission webhook policy.example.com denied the request: an owner label is required.")
		: state === "admission-denied" ? missing("denied", "Kubernetes denied patch deployments.apps in payments.")
		: state === "cluster-unavailable" ? missing("unavailable", "The cluster did not answer, so admission was not checked.")
		: available(defaulted);
	const live = state === "live-missing" ? missing("notFound", "This object does not exist in the cluster.")
		: state === "cluster-unavailable" ? missing("unavailable", "The cluster did not answer, so the live object is unknown.")
		: available(old);
	const replicas = /replicas: (\d+)/.exec(local.yaml)?.[1];
	const has = (part: ManifestPart) => part.state === "available";
	const fields = object.kind !== "Deployment" || (!has(admission) && !has(live)) ? [] : [
		{ path: "spec.replicas", ...(replicas && { local: replicas }), ...(has(admission) && replicas && { admission: replicas }), ...(has(live) && { live: "2" }) },
		{ path: "spec.revisionHistoryLimit", ...(has(admission) && { admission: "10" }), ...(has(live) && { live: "10" }) },
	];
	return { ...base, admission, live, fields };
}

interface ManifestArgs {
	request?: object;
}

export const manifestProjectsHandlers = {
	// SAFETY: only the typed wrappers in tauri-manifest-projects.ts invoke these commands, and each sends its complete request.
	inspect_manifest_project: (args: ManifestArgs) => inspectManifestProjectMock(args.request as ManifestProjectRequest),
	// SAFETY: as above.
	compare_manifest_entries: (args: ManifestArgs) => compareManifestEntriesMock(args.request as ManifestCompareRequest),
	// SAFETY: as above.
	resolve_manifest_owner: (args: ManifestArgs) => resolveManifestOwnerMock(args.request as ManifestOwnerRequest),
	// SAFETY: as above.
	compare_manifest_with_live: (args: ManifestArgs) => compareManifestWithLiveMock(args.request as ManifestLiveComparisonRequest),
};

/** What the desktop picker returns in fixtures. Browser scenarios select the same files. */
export const mockPickedProject = { label: "shop", files: mockProjectFiles, skipped: [{ path: "docs/logo.png", reason: "Only text files are read." }] };
