import type { ProfileCondition, ProfileLink, ProfileLinkState, ProfileObject, ProfileTarget, ProfileTone, ResourceProfile } from "@/lib/profile-types";
import type { TimestampTimezone } from "@/lib/settings";
import type { ResourceSummary } from "@/lib/types";
import type { ChipVariant } from "./constants";
import { objectLabel, WORKLOAD_VERSIONS } from "./delivery-objects";
import { zonedTimestamp } from "./delivery-trace";

// The text of the profile section. `rust/gpui/src/inspector/resource_profile/model.rs` says the same.

/** What to ask for an open resource, or null when no profile can cover it. `disabled` names the profiles that are off. */
export function profileTarget(resource: ResourceSummary, uid: string | undefined, disabled: string[]): ProfileTarget | null {
	const { kind, name, namespace } = resource;
	const apiVersion = resource.dynamic ? resource.apiVersion : WORKLOAD_VERSIONS.get(kind);
	if (!apiVersion || !namespace || (resource.apiVersion && resource.apiVersion !== apiVersion)) return null;
	return { apiVersion, kind, namespace, name, ...(uid && { uid }), ...(disabled.length > 0 && { disabled }) };
}

/** The detail to open for a linked object, or null when no live read found it. */
export function profileObjectResource(object: ProfileObject): ResourceSummary | null {
	const { plural, uid, namespace = null, ...identity } = object;
	if (!uid) return null;
	const resource = { ...identity, namespace, uid, age: "", health: "unknown" } satisfies ResourceSummary;
	if (!plural) return resource;
	const [group, version] = object.apiVersion.split("/");
	return { ...resource, group, version, plural, namespaced: namespace !== null, dynamic: true };
}

export interface ProfileRow {
	label: string;
	value?: string;
	badges: { label: string; tone: ChipVariant }[];
	note?: string;
	open?: { label: string; resource: ResourceSummary };
}

const TONES = { good: "success", attention: "warning", neutral: "neutral" } satisfies Record<ProfileTone, ChipVariant>;

/** A found object needs no badge: its button opens it. */
const LINK_STATES = {
	found: null,
	missing: ["Missing", "warning"],
	denied: ["Denied", "warning"],
	replaced: ["Replaced", "warning"],
	unowned: ["Not owned", "warning"],
	unsupported: ["Not checked", "neutral"],
	unavailable: ["Unavailable", "warning"],
	notSet: ["Not set", "neutral"],
} satisfies Record<ProfileLinkState, [string, ChipVariant] | null>;

export function sentence(text: string): string {
	return `${text.charAt(0).toUpperCase()}${text.slice(1)}${text.endsWith(".") ? "" : "."}`;
}

/** Whether it reports a problem of the object as it is now. */
export const needsAttention = ({ tone, stale }: ProfileCondition) => tone === "attention" && !stale;

const conditionStatus = ({ status }: ProfileCondition) => status ?? "Not reported";

function conditionBadges({ tone, stale }: ProfileCondition, label: string): ProfileRow["badges"] {
	// A value for an earlier generation says nothing about the object as it is now.
	return stale
		? [{ label, tone: "neutral" }, { label: "Earlier generation", tone: "warning" }]
		: [{ label, tone: TONES[tone] }];
}

const conditionNote = ({ reason, message }: ProfileCondition) => [reason, message].filter(Boolean).join(" · ") || undefined;

function linkRow({ label, object, state, message, condition }: ProfileLink): ProfileRow {
	const badge = LINK_STATES[state];
	const value = object && objectLabel(object);
	const resource = object && profileObjectResource(object);
	// The workload says why the linked object needs attention, since that is where the user meets the problem.
	const problem = condition && needsAttention(condition) ? conditionNote(condition) : undefined;
	return {
		label,
		value,
		badges: [
			...(badge ? [{ label: badge[0], tone: badge[1] }] : []),
			...(condition ? conditionBadges(condition, `${condition.type}: ${conditionStatus(condition)}`) : []),
		],
		note: [message && sentence(message), problem].filter(Boolean).join(" ") || undefined,
		...(value && resource && { open: { label: `Open ${value}`, resource } }),
	};
}

export function profileRows(profile: ResourceProfile, timezone: TimestampTimezone): ProfileRow[] {
	const conditions = profile.conditions.map((condition): ProfileRow => ({
		label: condition.type,
		badges: conditionBadges(condition, conditionStatus(condition)),
		note: conditionNote(condition),
	}));
	const facts = profile.facts.map(({ label, values, omitted }): ProfileRow => {
		const shown = values.map(({ text, time }) => (time ? `${zonedTimestamp(time, timezone)} (${text})` : text));
		if (omitted) shown.push(`${omitted} more`);
		return shown.length ? { label, value: shown.join(", "), badges: [] } : { label, badges: [{ label: "Not set", tone: "neutral" }] };
	});
	return [...conditions, ...facts, ...profile.links.map(linkRow)];
}
