import { gitOpsSelectionRevisionLabel } from "./surfaceTooltips";
import type {
	GitOpsSelection,
} from "@/lib/gitops-resource";
import type { PathStateTargetRef } from "@/lib/path-state";

export type { GitOpsSelection } from "@/lib/gitops-resource";
export { gitOpsSelectionResource } from "@/lib/gitops-resource";

export interface TargetGitOpsSelection {
	selection: GitOpsSelection | null;
	shouldResolve: boolean;
}

import { argoApplicationResourceNamespaces } from "@/features/resources";

export function selectedGitOpsApplicationRef(selection: GitOpsSelection | null): PathStateTargetRef | null {
	if (selection?.type !== "argoApp") return null;
	const { item } = selection;
	return { name: item.name, namespace: item.namespace ?? null, cluster: item.cluster };
}

export function resolveTargetGitOpsSelection(
	selections: GitOpsSelection[],
	targetApplication: PathStateTargetRef | null | undefined,
	dataReady: boolean,
): TargetGitOpsSelection {
	if (!targetApplication) return { selection: null, shouldResolve: false };
	const { name, namespace, cluster } = targetApplication;
	const selection =
		selections.find(
			(item) =>
				item.type === "argoApp" &&
				item.item.name === name &&
				(namespace == null || item.item.namespace === namespace) &&
				(cluster == null || item.item.cluster === cluster),
		) ?? null;
	return { selection, shouldResolve: Boolean(selection) || dataReady };
}

export function argoApplicationResourceNavigation(selection: GitOpsSelection) {
	if (selection.type !== "argoApp") return null;
	return {
		namespaces: argoApplicationResourceNamespaces(selection.item),
		gitOpsFilter: "",
		healthFilter: "all" as const,
		focusApplication: selection.item,
	};
}

export function gitOpsSelectionPrimaryAction(
	selection: GitOpsSelection,
): "openResources" | "details" {
	return selection.type === "argoApp" ? "openResources" : "details";
}

export function gitOpsDetailsActionKey(selection: GitOpsSelection): string {
	return `details:${gitOpsSelectionKey(selection)}`;
}

export function gitOpsSelectionKey(selection: GitOpsSelection): string {
	if (selection.type === "flux") {
		const { item } = selection;
		return [
			"flux",
			item.cluster,
			item.resourceKind.apiVersion,
			item.resourceKind.plural,
			item.namespace ?? "",
			item.name,
		].join(":");
	}
	const { item } = selection;
	return [selection.type, item.cluster, item.namespace ?? "", item.name].join(":");
}

export function gitOpsSelectionCells(selection: GitOpsSelection): string[] {
	if (selection.type === "argoAppSet") {
		const { item } = selection;
		return [item.name, item.namespace ?? "-", item.syncStatus ?? "-", item.healthStatus ?? "-", item.project ?? "-", item.sourceRepo ?? "-"];
	}
	if (selection.type === "argoProject") {
		const { item } = selection;
		return [item.name, item.namespace ?? "-", item.status ?? "-", item.description ?? "-", item.age];
	}
	if (selection.type === "flux") {
		const { item } = selection;
		return [`${item.resourceKind.kind}/${item.name}`, item.namespace ?? "-", item.readyStatus ?? "-", item.sourceName ?? "-", gitOpsSelectionRevisionLabel(selection) ?? "-", item.message ?? "-"];
	}
	const { item } = selection;
	return [item.name, item.namespace ?? "-", item.syncStatus ?? "-", item.healthStatus ?? "-", item.destinationNamespace ?? item.destinationServer ?? "-", item.sourceRepo ?? "-"];
}
