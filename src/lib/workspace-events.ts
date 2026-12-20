import type { ResourceEventSummary } from "./types";

export interface WorkspaceEvent {
	event: ResourceEventSummary;
	cluster: string;
	apiVersion?: string | null;
	kind?: string | null;
	namespace?: string | null;
	name?: string | null;
	uid?: string | null;
}

export interface WorkspaceEvents {
	items: WorkspaceEvent[];
	partial: boolean;
}
