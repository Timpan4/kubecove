import type { DeploymentRevision, StatefulSetRevision } from "@/lib/types";

export type WorkloadRevision = DeploymentRevision | StatefulSetRevision;

export function comparisonText(revision: WorkloadRevision): string | null {
	return "images" in revision ? revision.images : revision.podTemplateYaml;
}

export type DeploymentRevisionViewState = "loading" | "error" | "empty" | "single" | "compare";

export interface DeploymentRevisionSelection {
	selectedName: string | null;
	comparisonName: string | null;
}

export function deploymentRevisionViewState(
	isPending: boolean,
	isError: boolean,
	revisions: WorkloadRevision[],
): DeploymentRevisionViewState {
	if (isPending) return "loading";
	if (isError) return "error";
	if (revisions.length === 0) return "empty";
	if (revisions.length === 1) return "single";
	return "compare";
}

export function revisionLabel(revision: WorkloadRevision): string {
	return revision.revision == null ? revision.name : `Revision ${revision.revision}`;
}

export function reconcileRevisionSelection(
	revisions: WorkloadRevision[],
	selectedName: string | null,
	comparisonName: string | null,
): DeploymentRevisionSelection {
	const selected = revisions.some((revision) => revision.name === selectedName)
		? selectedName
		: (revisions[0]?.name ?? null);
	const comparison = revisions.some(
		(revision) => revision.name === comparisonName && revision.name !== selected,
	)
		? comparisonName
		: (revisions.find((revision) => revision.name !== selected)?.name ?? null);
	return { selectedName: selected, comparisonName: comparison };
}
