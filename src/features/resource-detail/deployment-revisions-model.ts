import type { DeploymentRevision, StatefulSetRevision, StatefulSetRevisions } from "@/lib/types";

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
	return revision.revision === null || revision.revision === undefined
		? revision.name
		: `Revision ${revision.revision}`;
}

export function reconcileRevisionSelection(
	revisions: WorkloadRevision[],
	selectedName: string | null,
	comparisonName: string | null,
	rollout?: Pick<StatefulSetRevisions, "updateRevision" | "currentRevision">,
): DeploymentRevisionSelection {
	function choose(choice: string | null, preferred?: string | null, exclude?: string | null) {
		for (const name of [choice, preferred]) {
			if (name && name !== exclude && revisions.some((row) => row.name === name)) return name;
		}
		return revisions.find((row) => row.name !== exclude)?.name ?? null;
	}
	const selected = choose(selectedName, rollout?.updateRevision);
	const comparison = choose(comparisonName, rollout?.currentRevision, selected);
	return { selectedName: selected, comparisonName: comparison };
}
