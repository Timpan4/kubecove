import type { StatusTone } from "@/components/status-badge-styles";
import type {
	ManifestChange,
	ManifestCompareSource,
	ManifestDiagnosticSeverity,
	ManifestEditRoute,
	ManifestEntryRef,
	ManifestFieldChange,
	ManifestFileUse,
	ManifestLiveComparison,
	ManifestOwnerCandidate,
	ManifestOwnership,
	ManifestPart,
	ManifestPartState,
	ManifestProjectEntry,
	ManifestProjectFile,
	ManifestProjectInspection,
} from "@/lib/manifest-projects-types";
import type { PlanItemOrigin, PlanObjectRef } from "@/lib/plans-types";

export const OFFLINE_NOTICE = "Offline preview. The cluster has not checked these objects.";
export const INCOMPLETE_NOTICE = "Some objects are missing from this preview.";
export const DRAFT_NOTICE = "Preview the draft first.";

export const objectName = ({ kind, namespace, name }: PlanObjectRef) => `${kind} ${namespace ? `${namespace}/` : ""}${name}`;
export const originLabel = ({ path, line }: PlanItemOrigin) => (line === undefined ? path : `${path}:${line}`);
export const entryKey = ({ kind, path }: ManifestEntryRef) => `${kind}:${path}`;
export const plural = (count: number, word: string) => `${count} ${word}${count === 1 ? "" : "s"}`;

export function entryLabel({ label, path, usedByEntry }: ManifestProjectEntry): string {
	return `${label}${path && path !== label ? ` (${path})` : ""}${usedByEntry ? ", used by another entry" : ""}`;
}

export const SEVERITY_TONES = { error: "error", warning: "warning", info: "info" } satisfies Record<ManifestDiagnosticSeverity, StatusTone>;

export function fileReader(use: ManifestFileUse, entries: readonly ManifestProjectEntry[]): string {
	if (use.type === "object") return objectName(use.object);
	return entries.find((entry) => entryKey(entry) === entryKey(use.entry))?.label ?? (use.entry.path || "Manifests");
}

/** Why the selected entry has no Plan, or null when it can be reviewed. */
export function planBlocker(inspection: ManifestProjectInspection | null, unpreviewed: boolean): string | null {
	if (unpreviewed) return DRAFT_NOTICE;
	if (!inspection) return "Wait for the preview.";
	if (inspection.selected?.kind === "helmChart") return "A chart is installed from Helm, not from here.";
	if (inspection.diagnostics.some(({ severity }) => severity === "error")) return "Fix the errors before you review a plan.";
	if (!inspection.complete) return INCOMPLETE_NOTICE;
	return inspection.objects.length === 0 ? "This entry has no objects." : null;
}

export interface CompareOption {
	key: string;
	label: string;
	source: ManifestCompareSource;
}

export interface CompareChoices {
	left: CompareOption;
	options: CompareOption[];
}

const entryOption = (entry: ManifestProjectEntry): CompareOption => ({
	key: entryKey(entry), label: entryLabel(entry), source: { type: "entry", entry: { kind: entry.kind, path: entry.path } },
});
const valuesOption = ({ path }: ManifestProjectFile): CompareOption => ({ key: path, label: path, source: { type: "values", path } });

/** What the selected entry can be compared with. Null when a chart has no values file of its own. */
export function compareChoices({ entries, files, selected }: ManifestProjectInspection): CompareChoices | null {
	const entry = selected && entries.find((candidate) => entryKey(candidate) === entryKey(selected));
	if (!entry) return null;
	if (entry.kind !== "helmChart") {
		return { left: entryOption(entry), options: entries.filter((other) => other.kind !== "helmChart" && other !== entry).map(entryOption) };
	}
	const prefix = entry.path ? `${entry.path}/` : "";
	const values = files.filter(({ role }) => role === "helmValues");
	const own = values.find(({ path }) => path === `${prefix}values.yaml` || path === `${prefix}values.yml`);
	return own ? { left: valuesOption(own), options: values.filter((file) => file !== own).map(valuesOption) } : null;
}

export const CHANGE_LABELS = {
	added: "added", removed: "removed", changed: "changed", notCompared: "not compared", unchanged: "unchanged",
} satisfies Record<ManifestChange, string>;

export function changeText({ left, right, redacted }: ManifestFieldChange): string {
	return redacted ? "Changed, value hidden" : `${left ?? "Not set"} → ${right ?? "Not set"}`;
}

export const PART_TITLES = {
	available: "Available", notFound: "Not in the cluster", denied: "Access denied", refused: "Refused", withheld: "Withheld", unavailable: "Unavailable",
} satisfies Record<ManifestPartState, string>;
export const PART_TONES = {
	available: "success", notFound: "info", denied: "error", refused: "error", withheld: "neutral", unavailable: "warning",
} satisfies Record<ManifestPartState, StatusTone>;

/** A missing part has no fields to show, which is not the same as a field that is not set. */
export function partValue(part: ManifestPart, value: string | undefined): string {
	return value ?? (part.state === "available" ? "Not set" : "Unknown");
}

export function comparisonVerdict({ local, admission, live, fields }: ManifestLiveComparison): string {
	if ([local, admission, live].some(({ state }) => state !== "available")) return "Not every version is available, so this does not show that they match.";
	return fields.length === 0 ? "The three versions have the same fields." : `${plural(fields.length, "field")} differ${fields.length === 1 ? "s" : ""}.`;
}

export function ownerName({ kind, controller, release, source }: ManifestOwnerCandidate): string {
	const directory = source?.path.slice(0, Math.max(0, source.path.lastIndexOf("/"))) || "project root";
	switch (kind) {
		case "argoSource": return `Argo CD Application ${controller?.name ?? "not named"}`;
		case "fluxSource": return `Flux ${controller?.kind ?? "source"} ${controller?.name ?? "not named"}`;
		case "helmValue": return `Helm release ${release ?? "not named"}`;
		case "kustomizeOverlay": return `Overlay ${directory}`;
		case "standaloneManifest": return `Manifest ${source?.path ?? "not in the open project"}`;
	}
}

export function decisionText({ decision, candidates }: ManifestOwnership): string {
	const [only] = candidates;
	if (decision === "decided" && only) return `Change this in ${ownerName(only)}.`;
	return decision === "ambiguous" ? "Several sources claim this object." : "No source found.";
}

export const ROUTE_LABELS = {
	localDraft: "Edit local draft", owningSource: "Open source", liveChange: "Change live object",
} satisfies Record<ManifestEditRoute["kind"], string>;

/** `namespace/name` of the only Helm release that owns the object. */
export function ownerRelease({ decision, candidates }: ManifestOwnership): { name: string; namespace: string } | null {
	const release = decision === "decided" ? candidates[0]?.release : undefined;
	const separator = release?.indexOf("/") ?? -1;
	return release && separator > 0 ? { namespace: release.slice(0, separator), name: release.slice(separator + 1) } : null;
}
