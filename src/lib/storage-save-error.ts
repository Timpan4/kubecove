import { writable } from "svelte/store";

/** Why the latest change could not be written to browser storage. The app shows it as a toast. */
export const storageSaveError = writable("");

export function reportStorageSaveError(message: string): void {
	// Cleared first, so a second failure shows after the first toast was dismissed.
	storageSaveError.set("");
	storageSaveError.set(message);
}
