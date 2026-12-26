import { createSubscriber } from "svelte/reactivity";
import type { RolloutDiagnosis, RolloutFact, RolloutObjectRef, RolloutObserved } from "@/lib/rollout-types";
import type { ResourceSummary } from "@/lib/types";
import { isSettled } from "./presentation";

// What KubeCove saw change during one investigation. It lives in memory only and
// compares the reads the rollout card already makes. The GPUI client keeps the
// same rules in rust/gpui/src/inspector/rollout/history.rs.

export const MAX_ENTRIES = 60;
/** More than one read lists: a Deployment, its ReplicaSet and 20 Pods. */
export const MAX_OBJECTS = 30;
/** Reads run every 15 s. Two missed ones in a row are a gap. */
export const MAX_SILENCE_MS = 40_000;

type EntryBase = { id: number; at: number };
export type ObjectEntry = EntryBase & { objectKey: string } & (
	| { kind: "first"; createdAt: string | null }
	| {
		kind: "change";
		field: RolloutFact["field"];
		from: string | null;
		to: string | null;
		/** Set when Kubernetes says when the new value came about. */
		recordedAt: string | null;
		/** When the object was last seen before a gap. The change happened at some point after it. */
		unwatchedSince: number | null;
	}
);
export type WatchEntry = EntryBase & (
	| { kind: "gap"; reason: string; from: number; to: number | null }
	| { kind: "source"; message: string }
);
export type HistoryEntry = ObjectEntry | WatchEntry;

export interface HistoryGroup {
	key: string;
	object: RolloutObjectRef;
	/** False once the latest read no longer lists the object. */
	current: boolean;
	entries: ObjectEntry[];
}

export interface Dropped {
	entries: number;
	objects: number;
	through: number;
}

export interface HistoryView {
	total: number;
	latest: HistoryEntry | null;
	/** One group per context and UID, the most recently changed first. */
	groups: HistoryGroup[];
	watching: WatchEntry[];
	dropped: Dropped | null;
}

interface Tracked {
	object: RolloutObjectRef;
	facts: RolloutFact[];
	seenAt: number;
	ticket: number;
}

export type WatchState = "opening" | "connected" | "lost" | "unavailable";

/** What identifies the object that a watch follows. */
export type WatchedResource = Pick<ResourceSummary, "cluster" | "kind" | "namespace" | "name" | "uid">;

interface WatchEvent {
	state: WatchState;
	message: string;
	at: number;
	/** The newest read that had started by then. */
	ticket: number;
}

function sameResource(left: WatchedResource, right: WatchedResource): boolean {
	return left.cluster === right.cluster && left.kind === right.kind && left.namespace === right.namespace
		&& left.name === right.name && left.uid === right.uid;
}

export interface ObservedRead {
	ticket: number;
	diagnosis: RolloutDiagnosis;
}

let tickets = 0;
/** Orders reads by when they started. Taken before a read is sent. */
export function readTicket(): number {
	return ++tickets;
}

function objectKey({ cluster, uid }: RolloutObjectRef): string {
	return JSON.stringify([cluster, uid]);
}

const WATCH_SOURCE = "watch";

/**
 * Whether the read tried `kind` again. One that stops earlier says nothing about it: no replica
 * counts means that the Deployment was not reached, and Pods are listed only for a known new ReplicaSet.
 */
function wasRead(kind: string, diagnosis: RolloutDiagnosis): boolean {
	// Also a finished rollout, which reads nothing else, lists the Deployment it read.
	if (kind === "Deployment") return diagnosis.observed.some(({ object }) => object.kind === kind);
	if (isSettled(diagnosis)) return false;
	if (kind === "Pod") return diagnosis.newRevision !== null;
	return kind === "Event" || diagnosis.replicas !== null;
}

export class ObservedHistory {
	#scope: string | null = null;
	/** Reads that started before this belong to a scope that is gone. */
	#scopeTicket = 0;
	#objects = new Map<string, Tracked>();
	#entries: HistoryEntry[] = [];
	#nextId = 0;
	#dropped: Dropped | null = null;
	#last: { ticket: number; at: number; quiet: boolean } | null = null;
	/** Only a read that started after `resume` proves that the gap is over. */
	#gap: { id: number; resume: number } | null = null;
	#link: Pick<WatchEvent, "state" | "message"> = { state: "opening", message: "" };
	/** The watch of a resource that no read has placed in this investigation yet, or in another one. */
	#pending: { resource: WatchedResource; events: WatchEvent[] } | null = null;
	#sources = new Map<string, string>();
	#update: () => void = () => {};
	#track = createSubscriber((update) => {
		this.#update = update;
		return () => (this.#update = () => {});
	});

	/** Clears everything when the workspace reads from somewhere else. */
	setScope(scope: string): void {
		if (scope === this.#scope) return;
		this.#scope = scope;
		this.#scopeTicket = tickets;
		this.#pending = null;
		this.#link = { state: "opening", message: "" };
		this.#clear();
		this.#update();
	}

	/** A view starts reading. Whatever happened since the last read was not watched. */
	open(): void {
		if (this.#last) this.#last = { ...this.#last, quiet: false };
	}

	/** The state of the watch the resource details already hold. */
	watch(resource: WatchedResource, state: WatchState, now: number, message = ""): void {
		const event = { state, message, at: now, ticket: tickets };
		if (!this.#covers(resource)) {
			const held = this.#pending && sameResource(this.#pending.resource, resource) ? this.#pending.events : [];
			// The first and the last of each state tell what was missed, however often the watch reconnects.
			const first = held.findIndex((item) => item.state === state);
			const events = held.filter((item, index) => item.state !== state || index === first);
			this.#pending = { resource, events: [...events, event] };
			return;
		}
		this.#pending = null;
		// No read may follow: a Pod without a rollout is only read when its watch reports a change.
		this.#follow(event);
		this.#update();
	}

	/** A read of `resource` failed, so what it would have shown is unknown. */
	failed(resource: ResourceSummary, message: string, now: number): void {
		if (!this.#last || now < this.#last.at || !this.#covers(resource)) return;
		this.#interrupt(`Rollout evidence could not be read: ${message}`, this.#last.at, now);
		this.#update();
	}

	/** Whether the read added an entry, so what else shows these objects can be older than it. */
	observe({ ticket, diagnosis }: ObservedRead, now: number): boolean {
		if (ticket <= this.#scopeTicket || ticket <= (this.#last?.ticket ?? 0)) return false;
		const { observed } = diagnosis;
		if (observed.length === 0) return false;
		const events = this.#pending?.events ?? [];
		this.#pending = null;
		if (observed.some((item) => this.#objects.has(objectKey(item.object)))) {
			for (const event of events) this.#follow(event);
		} else {
			// Nothing in common with the last objects is another investigation.
			this.#clear();
			this.#link = events.at(-1) ?? this.#link;
		}
		const firstId = this.#nextId;
		const last = this.#last;
		if (this.#link.state === "lost") {
			// Also for the first read: nothing watches what happens after it.
			this.#interrupt("Live updates were lost.", last?.at ?? now, now);
		} else if (last && !last.quiet && now - last.at > MAX_SILENCE_MS) {
			// This read already ends the silence.
			this.#interrupt("KubeCove was not reading these objects.", last.at, now, 0);
		}
		this.#compareSources(diagnosis, now);
		for (const item of observed) this.#compare(item, ticket, now);
		if (this.#gap && this.#link.state !== "lost" && ticket > this.#gap.resume) {
			const { id } = this.#gap;
			this.#entries = this.#entries.map((entry) => entry.id === id && entry.kind === "gap" ? { ...entry, to: now } : entry);
			this.#gap = null;
		}
		// A Pod without a Deployment is only read again when its watch reports a change.
		this.#last = { ticket, at: now, quiet: diagnosis.state === "notApplicable" };
		this.#evictObjects(ticket);
		this.#update();
		return this.#nextId !== firstId;
	}

	/** The history that `resource` belongs to, or null when there is nothing to show. */
	view(resource: ResourceSummary): HistoryView | null {
		this.#track();
		if (!this.#covers(resource) || (this.#entries.length === 0 && !this.#dropped)) return null;
		const groups = new Map<string, HistoryGroup>();
		const watching: WatchEntry[] = [];
		const newest = [...this.#entries].reverse();
		for (const entry of newest) {
			if (entry.kind === "gap" || entry.kind === "source") {
				watching.push(entry);
				continue;
			}
			const tracked = this.#objects.get(entry.objectKey);
			if (!tracked) continue;
			const group = groups.get(entry.objectKey);
			if (group) group.entries.push(entry);
			else {
				groups.set(entry.objectKey, {
					key: entry.objectKey,
					object: tracked.object,
					current: tracked.ticket === this.#last?.ticket,
					entries: [entry],
				});
			}
		}
		return {
			total: newest.length,
			latest: newest.find((entry) => entry.kind !== "source") ?? null,
			groups: [...groups.values()],
			watching,
			dropped: this.#dropped,
		};
	}

	#clear(): void {
		this.#objects.clear();
		this.#sources.clear();
		this.#entries = [];
		this.#dropped = null;
		this.#last = null;
		this.#gap = null;
	}

	/** Applies what the watch of an object in this investigation reported. */
	#follow({ state, message, at, ticket }: WatchEvent): void {
		const wasLost = this.#link.state === "lost";
		this.#link = { state, message };
		if (state === "lost") this.#interrupt("Live updates were lost.", at, at, ticket);
		else if (wasLost && this.#gap) this.#gap = { ...this.#gap, resume: ticket };
		this.#compareWatch(at);
	}

	#covers({ cluster, uid, kind, namespace, name }: WatchedResource): boolean {
		if (uid) return this.#objects.has(JSON.stringify([cluster, uid]));
		return [...this.#objects.values()].some(({ object }) =>
			object.cluster === cluster && object.kind === kind && object.namespace === namespace && object.name === name);
	}

	#interrupt(reason: string, from: number, now: number, resume = tickets): void {
		if (this.#gap) return;
		const id = this.#nextId;
		this.#push({ id, at: now, kind: "gap", reason, from, to: null });
		this.#gap = { id, resume };
	}

	#compare({ object, createdAt, facts }: RolloutObserved, ticket: number, now: number): void {
		const key = objectKey(object);
		const before = this.#objects.get(key);
		this.#objects.set(key, { object, facts, seenAt: now, ticket });
		if (!before) {
			if (this.#last) this.#push({ id: this.#nextId, at: now, objectKey: key, kind: "first", createdAt: createdAt ?? null });
			return;
		}
		// An object the last read did not list was not watched either.
		const watched = !this.#gap && before.ticket === this.#last?.ticket;
		for (const field of new Set([...before.facts, ...facts].map((fact) => fact.field))) {
			const old = before.facts.find((fact) => fact.field === field);
			const next = facts.find((fact) => fact.field === field);
			if (old?.value === next?.value) continue;
			const recordedAt = next?.recordedAt ?? null;
			this.#push({
				id: this.#nextId,
				at: now,
				objectKey: key,
				kind: "change",
				field,
				from: old?.value ?? null,
				to: next?.value ?? null,
				// The time of an earlier change does not describe this one.
				recordedAt: recordedAt === (old?.recordedAt ?? null) ? null : recordedAt,
				unwatchedSince: watched ? null : before.seenAt,
			});
		}
	}

	#compareSources(diagnosis: RolloutDiagnosis, now: number): void {
		const sources = new Map<string, string>();
		for (const [key, message] of this.#sources) {
			if (key === WATCH_SOURCE || !wasRead(key, diagnosis)) sources.set(key, message);
		}
		for (const gap of diagnosis.gaps) {
			if (gap.status === "denied" || gap.status === "failed") sources.set(gap.kind, gap.message);
		}
		for (const [key, message] of sources) {
			if (!this.#sources.has(key)) this.#push({ id: this.#nextId, at: now, kind: "source", message });
		}
		for (const key of this.#sources.keys()) {
			if (sources.has(key)) continue;
			this.#push({ id: this.#nextId, at: now, kind: "source", message: `${key} evidence can be read again.` });
		}
		this.#sources = sources;
		this.#compareWatch(now);
	}

	/** Records once that live updates became unavailable, and once that they are back. */
	#compareWatch(now: number): void {
		const known = this.#sources.has(WATCH_SOURCE);
		let message: string;
		if (this.#link.state === "unavailable" && !known) {
			message = `Live updates are unavailable: ${this.#link.message}`;
			this.#sources.set(WATCH_SOURCE, message);
		} else if (this.#link.state === "connected" && known) {
			// Only a connected watch proves that live updates are back.
			message = "Live updates are available again.";
			this.#sources.delete(WATCH_SOURCE);
		} else return;
		this.#push({ id: this.#nextId, at: now, kind: "source", message });
	}

	#push(entry: HistoryEntry): void {
		this.#nextId += 1;
		this.#entries = [...this.#entries, entry];
		if (this.#entries.length <= MAX_ENTRIES) return;
		// A gap that is still open stays, so that a later read can close it.
		const oldest = this.#entries.findIndex(({ id }) => id !== this.#gap?.id);
		this.#drop(1, 0, this.#entries[oldest].at);
		this.#entries = this.#entries.toSpliced(oldest, 1);
	}

	#evictObjects(ticket: number): void {
		while (this.#objects.size > MAX_OBJECTS) {
			const oldest = [...this.#objects].filter(([, item]) => item.ticket !== ticket)
				.sort(([, left], [, right]) => left.ticket - right.ticket)[0];
			if (!oldest) return;
			const [key, { seenAt }] = oldest;
			this.#objects.delete(key);
			const kept = this.#entries.filter((entry) => !("objectKey" in entry) || entry.objectKey !== key);
			this.#drop(this.#entries.length - kept.length, 1, seenAt);
			this.#entries = kept;
		}
	}

	#drop(entries: number, objects: number, through: number): void {
		this.#dropped = {
			entries: (this.#dropped?.entries ?? 0) + entries,
			objects: (this.#dropped?.objects ?? 0) + objects,
			through: Math.max(this.#dropped?.through ?? 0, through),
		};
	}
}

const FIELDS = {
	readiness: "Readiness",
	restarts: "Restarts",
	revision: "Revision",
	images: "Images",
	owner: "Owner",
} satisfies Record<RolloutFact["field"], string>;

export const UNWATCHED = "Changed at some point while not watching";
export const NOT_IN_LATEST_READ = "Not in the latest read";
export const HISTORY_NOTE = "Kept in memory for this investigation only.";

export function entryText(entry: HistoryEntry): string {
	switch (entry.kind) {
		case "first": return "First observed";
		case "change": return `${FIELDS[entry.field]} changed from ${entry.from ?? "not reported"} to ${entry.to ?? "not reported"}`;
		case "gap": return entry.to === null ? `Not watching. ${entry.reason}` : `Was not watching. ${entry.reason}`;
		case "source": return entry.message;
	}
}

/** When it was seen and when Kubernetes says it happened, each with its label. */
export function entryTimes(entry: HistoryEntry, time: (value: number | string) => string): string[] {
	const observed = `KubeCove observed ${time(entry.at)}`;
	switch (entry.kind) {
		case "first": return entry.createdAt ? [observed, `Kubernetes recorded creation ${time(entry.createdAt)}`] : [observed];
		case "change": return [
			entry.unwatchedSince === null ? observed : `KubeCove looked ${time(entry.unwatchedSince)} and ${time(entry.at)}`,
			...(entry.recordedAt ? [`Kubernetes recorded ${time(entry.recordedAt)}`] : []),
		];
		case "gap": return [entry.to === null ? `Since ${time(entry.from)}` : `From ${time(entry.from)} to ${time(entry.to)}`];
		case "source": return [observed];
	}
}

export function droppedText({ entries, objects }: Dropped): string {
	const parts = [
		...(entries > 0 ? [`${entries} older ${entries === 1 ? "entry" : "entries"}`] : []),
		...(objects > 0 ? [`${objects} ${objects === 1 ? "object" : "objects"}`] : []),
	];
	return `Dropped ${parts.join(" and ")} to stay within the limit. Earlier history is incomplete.`;
}

export function unobservedText(pods: number): string {
	return `${pods} more ${pods === 1 ? "Pod is" : "Pods are"} not followed.`;
}
