import type { ResourceSummary } from "@/lib/types";

const podKey = ({ cluster, namespace, name }: ResourceSummary) => JSON.stringify([cluster, namespace, name]);
let requested = $state<string | null>(null);

/** Asks the Pod's Debug containers section to open its form, which waits for the section to load. */
export function requestDebugContainer(pod: ResourceSummary): void {
	requested = podKey(pod);
}

/** True once for each request for this Pod. */
export function takeDebugRequest(pod: ResourceSummary): boolean {
	if (requested !== podKey(pod)) return false;
	requested = null;
	return true;
}
