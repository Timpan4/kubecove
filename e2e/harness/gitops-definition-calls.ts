import { parse, stringify } from "yaml";
import type { DefinitionIntent, DefinitionPreview, DefinitionRelation } from "../../src/lib/gitops-definitions-types";
import type { PlanSelectedObject } from "../../src/lib/plans-types";
import { getGitopsDefinition, previewGitopsDefinition, reviewGitopsDefinition } from "../../src/lib/tauri-gitops-definitions";
import type { LabObject } from "./lab-owner";
import { outcomeOf, runPlan } from "./plan-calls";
import { isStaleReview, submitReviewed } from "./recovery-proof";
import { type Lab, recoveryTarget, resourceArgument } from "./recovery-session";

type Live = LabObject & { metadata: { uid: string } };

/** Every call of the `gitops_definitions` area that the lab specs make. */
export function definitionCalls(lab: Lab) {
	const read = (object: LabObject) => lab.get<Live>(resourceArgument(object), object.metadata.name, object.metadata.namespace);
	const selected = async (object: LabObject): Promise<PlanSelectedObject> => recoveryTarget(await read(object));

	const preview = (intent: DefinitionIntent, connection?: string) =>
		previewGitopsDefinition(lab.client, { clusterContext: lab.admin, intent, argoConnectionId: connection, workspaceId: connection });
	/** Reviews exactly the target set of `previewed`. */
	const review = (intent: DefinitionIntent, previewed: DefinitionPreview, connection?: string) =>
		reviewGitopsDefinition(lab.client, { definition: { clusterContext: lab.admin, intent, argoConnectionId: connection, workspaceId: connection }, targetDigest: previewed.targetDigest });

	/** A new definition, as a user would write it. */
	const written = (...objects: LabObject[]): DefinitionIntent => ({ action: "change", files: objects.map((object) => ({ path: `${object.metadata.name}.yaml`, content: stringify(object) })) });
	/** The draft KubeCove makes from the live objects, with one edit in each. */
	async function edited(objects: LabObject[], edit: (draft: LabObject) => void): Promise<DefinitionIntent> {
		const files = await Promise.all(objects.map(async (object) => {
			const { route, files: [file, ...others] } = await getGitopsDefinition(lab.client, { clusterContext: lab.admin, target: await selected(object) });
			if (!file || others.length || route.kind !== "direct") throw new Error(`${object.metadata.name} gave no direct draft: ${route.message}`);
			const draft: LabObject = parse(file.content);
			edit(draft);
			return { path: `${object.metadata.name}.yaml`, content: stringify(draft) };
		}));
		return { action: "change", files };
	}
	const retired = async (object: LabObject, mode: "cascade" | "orphan"): Promise<DefinitionIntent> => ({ action: "retire", target: await selected(object), mode });

	/** Previews, reviews and applies. Only a refusal that wrote nothing gets a new review. */
	async function apply(makeIntent: () => Promise<DefinitionIntent>) {
		const { result } = await submitReviewed(async () => {
			const intent = await makeIntent();
			const previewed = await preview(intent);
			if (previewed.directBlockedReason) throw new Error(previewed.directBlockedReason);
			return { previewed, plan: (await review(intent, previewed)).plan };
		}, async ({ previewed, plan }) => {
			if (!plan.reviewId) throw new Error(`KubeCove did not offer the change: ${plan.blockedReason ?? "no reason"}`);
			const run = await runPlan(lab, plan.reviewId);
			const stale = run.items.find(({ message }) => message && isStaleReview(message));
			if (stale && run.items.every(({ state }) => state !== "applied" && state !== "unconfirmed")) throw new Error(stale.message);
			if (run.state !== "completed") throw new Error(`the Plan ended as ${run.state}: ${run.items.map((item) => `${outcomeOf(item)} ${item.message ?? ""}`).join("; ")}`);
			return previewed;
		});
		return result;
	}
	return { read, selected, preview, review, written, edited, retired, apply };
}

/** What a preview says about the related objects, by name. */
export function predicted({ targets }: DefinitionPreview, relation: DefinitionRelation) {
	return Object.fromEntries(targets.filter((target) => target.relation === relation).map(({ object, effect }) => [object.name, effect]).sort());
}

export type Snapshot = Record<string, { uid: string; spec: string }>;
export const snapshotOf = (objects: LabObject[]): Snapshot => Object.fromEntries(objects.map((object) => [object.metadata.name, { uid: recoveryTarget(object).uid, spec: JSON.stringify(object.spec) }]));

/** The same words, from two reads of the cluster. A replaced object counts as removed and added. */
export function observed(before: Snapshot, after: Snapshot) {
	const effect = (name: string) => {
		const [old, now] = [before[name], after[name]];
		if (!old) return "added";
		if (!now) return "removed";
		if (old.uid !== now.uid) return "replaced";
		return old.spec === now.spec ? "unchanged" : "changed";
	};
	return Object.fromEntries([...new Set([...Object.keys(before), ...Object.keys(after)])].sort().map((name) => [name, effect(name)]));
}
