/**
 * What a module keeps outside the query cache, dropped when the browser session ends. The next
 * session may belong to another person. A module registers itself, so the shell does not load it.
 */
const listeners = new Set<() => void>();

export function onSessionEnd(forget: () => void): void {
	listeners.add(forget);
}

export function sessionEnded(): void {
	for (const forget of listeners) forget();
}
