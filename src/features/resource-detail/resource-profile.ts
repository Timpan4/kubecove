import type { ProfileLink, ProfileLinkState, ProfileObject, ProfileTarget, ProfileTone, ResourceProfile } from "@/lib/profile-types";
import type { TimestampTimezone } from "@/lib/settings";
import type { ResourceSummary } from "@/lib/types";
import type { ChipVariant } from "./constants";
import { objectLabel, WORKLOAD_VERSIONS } from "./delivery-objects";
import { zonedTimestamp } from "./delivery-trace";

// The text of the profile section. `rust/gpui/src/inspector/resource_profile/model.rs` says the same.

/** What to ask for an open resource, or null when no profile can cover it. */
export function profileTarget(resource: ResourceSummary, uid: string | undefined): ProfileTarget | null {
	const { kind, name, namespace } = resource;
	const apiVersion = resource.dynamic ? resource.apiVersion : WORKLOAD_VERSIONS.get(kind);
	if (!apiVersion || !namespace || (resource.apiVersion && resource.apiVersion !== apiVersion)) return null;
	return { apiVersion, kind, namespace, name, ...(uid && { uid }) };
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

function sentence(text: string): string {
	return `${text.charAt(0).toUpperCase()}${text.slice(1)}${text.endsWith(".") ? "" : "."}`;
}

function linkRow({ label, object, state, message }: ProfileLink): ProfileRow {
	const badge = LINK_STATES[state];
	const value = object && objectLabel(object);
	const resource = object && profileObjectResource(object);
	return {
		label,
		value,
		badges: badge ? [{ label: badge[0], tone: badge[1] }] : [],
		note: message && sentence(message),
		...(value && resource && { open: { label: `Open ${value}`, resource } }),
	};
}

export function profileRows(profile: ResourceProfile, timezone: TimestampTimezone): ProfileRow[] {
	const conditions = profile.conditions.map(({ type, status, tone, reason, message, stale }): ProfileRow => ({
		label: type,
		// A value for an earlier generation says nothing about the object as it is now.
		badges: stale
			? [{ label: status ?? "Not reported", tone: "neutral" }, { label: "Earlier generation", tone: "warning" }]
			: [{ label: status ?? "Not reported", tone: TONES[tone] }],
		note: [reason, message].filter(Boolean).join(" · ") || undefined,
	}));
	const facts = profile.facts.map(({ label, values, omitted }): ProfileRow => {
		const shown = values.map(({ text, time }) => (time ? `${zonedTimestamp(time, timezone)} (${text})` : text));
		if (omitted) shown.push(`${omitted} more`);
		return shown.length ? { label, value: shown.join(", "), badges: [] } : { label, badges: [{ label: "Not set", tone: "neutral" }] };
	});
	return [...conditions, ...facts, ...profile.links.map(linkRow)];
}
