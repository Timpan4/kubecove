import { type Readable, writable } from "svelte/store";
import type { FleetContextLabels } from "./fleet-types";
import { isRecord, isString } from "./type-guards";

/** The longest label the page accepts. */
export const FLEET_LABEL_LENGTH = 40;
const STORAGE_KEY = "kubecove-context-labels";

type LabelsByContext = ReadonlyMap<string, FleetContextLabels>;
type Storage = Pick<globalThis.Storage, "getItem" | "setItem">;

const clean = (value: string | undefined) => value?.trim().slice(0, FLEET_LABEL_LENGTH) || undefined;

function labels(environment: string | undefined, team: string | undefined): FleetContextLabels {
	const [ownEnvironment, ownTeam] = [clean(environment), clean(team)];
	return { ...(ownEnvironment && { environment: ownEnvironment }), ...(ownTeam && { team: ownTeam }) };
}

function read(storage: Storage): LabelsByContext {
	let stored: unknown;
	try {
		stored = JSON.parse(storage.getItem(STORAGE_KEY) ?? "{}");
	} catch {
		return new Map();
	}
	if (!isRecord(stored)) return new Map();
	return new Map(Object.entries(stored).flatMap(([context, value]) => {
		if (!isRecord(value)) return [];
		const { environment, team } = value;
		return [[context, labels(isString(environment) ? environment : undefined, isString(team) ? team : undefined)] as const];
	}));
}

export interface FleetLabelStore extends Readable<LabelsByContext> {
	/** Replaces the labels of one context. Throws, and changes nothing, if they cannot be saved. */
	setLabels: (context: string, next: FleetContextLabels) => void;
}

/** The environment and team the user assigned to each context, in this browser (ADR 0055). */
export function createFleetLabelStore(storage: Storage = globalThis.localStorage): FleetLabelStore {
	const { subscribe, set } = writable(read(storage));
	return {
		subscribe,
		setLabels(context, { environment, team }) {
			// Another tab can have saved labels since this page read them.
			const changed = new Map(read(storage));
			const next = labels(environment, team);
			if (next.environment || next.team) changed.set(context, next);
			else changed.delete(context);
			storage.setItem(STORAGE_KEY, JSON.stringify(Object.fromEntries(changed)));
			set(changed);
		},
	};
}
