import type { RolloutGap } from "./rollout-types";
import type { StorageDiagnosis } from "./storage-diagnosis";
import type { WorkloadDiagnosis } from "./workload-diagnosis-types";

// `rust/gpui/src/inspector/partial.rs` writes the same labels.

const STATES = new Map<string, string>([
	["denied", "denied"],
	["failed", "not read"],
	["unavailable", "not read"],
	["truncated", "truncated"],
]);
/** The lists a workload diagnosis names at the start of a gap's message. */
const LISTS = new Set(["Events", "Nodes", "Pods", "ReplicaSets", "Jobs", "HorizontalPodAutoscalers", "Claims"]);

/** `gaps` holds what each gap was about, or nothing for a gap that is not one failed read. */
function partialLabel(gaps: (string | undefined)[]): string | undefined {
	const [first] = gaps;
	if (gaps.length === 0) return undefined;
	return first && gaps.every((gap) => gap === first) ? `Partial · ${first}` : "Partial";
}

function unread(what: string | undefined, state: string): string | undefined {
	const label = STATES.get(state);
	return what && label && `${what} ${label}`;
}

/** The badge beside a diagnosis heading when evidence is missing. The gaps themselves are explained below it. */
export function rolloutPartial(gaps: RolloutGap[]): string | undefined {
	return partialLabel(gaps.map(({ kind, status }) => unread(`${kind}s`, status)));
}

export function workloadPartial(gaps: WorkloadDiagnosis["gaps"]): string | undefined {
	return partialLabel(gaps.map(({ object, message, reason }) => {
		const [subject, ...rest] = message.split(": ");
		const list = rest.length > 0 ? subject?.split(/[ ,]/).find((word) => LISTS.has(word)) : undefined;
		return unread(object?.kind ?? list, reason);
	}));
}

function storageSubject(label: string): string | undefined {
	if (label.endsWith(" Events")) return "Events";
	if (label.startsWith("Pods ")) return "Pods";
	if (label.startsWith("PersistentVolumeClaim ")) return "PersistentVolumeClaims";
	if (label.startsWith("PersistentVolume ")) return "PersistentVolumes";
	return label.includes("StorageClass") ? "StorageClasses" : undefined;
}

function storageState(value: string): string {
	if (value.startsWith("Permission denied")) return "denied";
	return value.startsWith("Only part") ? "truncated" : "failed";
}

export function storagePartial({ claims, omittedClaims }: Pick<StorageDiagnosis, "claims" | "omittedClaims">): string | undefined {
	const gaps = claims.flatMap(({ unknown }) => unknown.map(({ label, value }) => unread(storageSubject(label), storageState(value))));
	if (omittedClaims > 0) gaps.push(unread("Claims", "truncated"));
	return partialLabel(gaps);
}
