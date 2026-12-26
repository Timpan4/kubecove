import { type Readable, readable } from "svelte/store";
import { persist } from "zustand/middleware";
import { createStore } from "zustand/vanilla";
import { isRecord, isString } from "./type-guards";

const PROFILE_PREFERENCES_STORAGE_KEY = "kubecove-resource-profiles";

interface ProfilePreferences {
	/** IDs of the bundled profiles that are off, sorted. */
	disabled: string[];
}

const preferences = createStore<ProfilePreferences>()(
	persist((): ProfilePreferences => ({ disabled: [] }), {
		name: PROFILE_PREFERENCES_STORAGE_KEY,
		merge: (saved, current) =>
			isRecord(saved) && Array.isArray(saved.disabled) ? { disabled: saved.disabled.filter(isString) } : current,
	}),
);

export const disabledProfiles: Readable<string[]> = readable(preferences.getState().disabled, (set) => {
	set(preferences.getState().disabled);
	return preferences.subscribe(({ disabled }) => set(disabled));
});

export function setProfileEnabled(id: string, enabled: boolean): void {
	preferences.setState(({ disabled }) => {
		const others = disabled.filter((other) => other !== id);
		return { disabled: enabled ? others : [...others, id].sort() };
	});
}
