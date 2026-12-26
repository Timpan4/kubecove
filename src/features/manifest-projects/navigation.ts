export const OPEN_MANIFESTS_EVENT = "kubecove:open-manifests";

/** Asks the workspace shell for the Manifests page. The page reads what to show from the project store. */
export function openManifests(): void {
	globalThis.window?.dispatchEvent(new Event(OPEN_MANIFESTS_EVENT));
}

export function onOpenManifests(listener: () => void): () => void {
	window.addEventListener(OPEN_MANIFESTS_EVENT, listener);
	return () => window.removeEventListener(OPEN_MANIFESTS_EVENT, listener);
}
