import type { JsonObject, JsonValue } from "../../lib/types";
import { isNumber, isRecord, isString } from "../../lib/type-guards";

// Pod-only evidence for a container whose current waiting reason is an image pull failure.
// It reads only the raw Pod status that the details read already returns; it never infers a cause.

export const IMAGE_PULL_REASONS = ["ErrImagePull", "ImagePullBackOff"] as const;

export type ImagePullReason = (typeof IMAGE_PULL_REASONS)[number];

export interface ImagePullEvidence {
	container: string;
	containerType: "init" | "container" | "ephemeral";
	image: string | undefined;
	reason: ImagePullReason;
	message: string | undefined;
	previousState: string | undefined;
}

const STATUS_LISTS = [
	["initContainerStatuses", "init"],
	["containerStatuses", "container"],
	["ephemeralContainerStatuses", "ephemeral"],
] as const;

function nonEmptyString(value: JsonValue | undefined): string | undefined {
	return isString(value) && value.trim().length > 0 ? value : undefined;
}

function firstStateEntry(
	state: JsonValue | undefined,
): { name: string; body: JsonObject } | undefined {
	if (!isRecord(state)) return undefined;
	for (const [name, body] of Object.entries(state)) {
		if (isRecord(body)) return { name, body };
	}
	return undefined;
}

function isImagePullReason(value: JsonValue | undefined): value is ImagePullReason {
	return IMAGE_PULL_REASONS.some((reason) => reason === value);
}

// `terminated - Error (exit 1)`, matching the state wording in the Containers table.
function previousStateLabel(lastState: JsonValue | undefined): string | undefined {
	const entry = firstStateEntry(lastState);
	if (!entry) return undefined;
	const reason = nonEmptyString(entry.body.reason);
	const exitCode = isNumber(entry.body.exitCode) ? entry.body.exitCode : undefined;
	const base = reason ? `${entry.name} - ${reason}` : entry.name;
	return exitCode === undefined ? base : `${base} (exit ${exitCode})`;
}

export function imagePullEvidence(
	status: JsonObject | undefined,
	kind: string,
): ImagePullEvidence[] {
	if (!status || kind !== "Pod") return [];
	const evidence: ImagePullEvidence[] = [];
	for (const [key, containerType] of STATUS_LISTS) {
		const list = status[key];
		if (!Array.isArray(list)) continue;
		for (const item of list) {
			if (!isRecord(item)) continue;
			const waiting = firstStateEntry(item.state);
			if (waiting?.name !== "waiting") continue;
			if (!isImagePullReason(waiting.body.reason)) continue;
			evidence.push({
				container: nonEmptyString(item.name) ?? "Name not reported",
				containerType,
				image: nonEmptyString(item.image),
				reason: waiting.body.reason,
				message: nonEmptyString(waiting.body.message),
				previousState: previousStateLabel(item.lastState),
			});
		}
	}
	return evidence;
}
