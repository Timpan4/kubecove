import type { SourceConsumers } from "../../../src/lib/source-consumers-types";
import { consumerObjects, scriptedSourceTargets } from "../../../src/lib/tauri-dev-mock-source-consumers";
import type { createDevMockTauriClient } from "../../../src/lib/tauri-dev-mocks";
import type { ResourceDetailsFull } from "../../../src/lib/types";

/** What one lookup found, with the other contexts it was asked to read. */
interface Answer {
	contexts: string[];
	found: SourceConsumers;
}

/**
 * What uses each mock source, once per set of other contexts a workspace can add, and the details of
 * the objects only that list opens. `other` answers for a source without its own entry.
 */
export async function exportSourceConsumers(client: ReturnType<typeof createDevMockTauriClient>, contexts: string[]) {
	const scripted: Answer[] = [];
	const other: Answer[] = [];
	for (const clusterContext of contexts) {
		const read = async (key: string, others: string[]): Promise<Answer> => {
			const [kind, namespace, name] = key.split("/");
			const found = await client.invoke<SourceConsumers>("get_source_consumers", { clusterContext, target: { kind, namespace, name }, scope: { contexts: others, namespaces: [] } });
			return { contexts: others, found };
		};
		const scopes: string[][] = [[]];
		for (const name of contexts) {
			if (name !== clusterContext) scopes.push(...scopes.map((set) => [...set, name]));
		}
		for (const others of scopes) {
			for (const key of scriptedSourceTargets(clusterContext)) scripted.push(await read(key, others));
			other.push(await read("GitRepository/default/unused", others));
		}
	}
	const details: ResourceDetailsFull[] = [];
	for (const { cluster, kind, name, namespace } of consumerObjects) {
		details.push(await client.invoke<ResourceDetailsFull>("get_resource_details", { clusterContext: cluster, kind, name, namespace }));
	}
	return { consumers: { scripted, other }, details };
}
