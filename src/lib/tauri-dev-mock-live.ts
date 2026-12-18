import type { StreamChannel } from "./stream-channel";
import { mockTiming } from "./tauri-dev-mock-timing";
import { OVERFLOW_EVENTS } from "./tauri-dev-mock-scroll";
import type { ResourceEventSummary, ResourceSummary, ResourceWatchStart, StreamMessage } from "./types";

export const LIVE_EVENTS: ResourceEventSummary[] = [
    { eventType: "Normal", reason: "LiveOlder", message: "Older scripted event", count: 1, lastSeen: "2m", lastSeenAt: "2026-06-29T10:01:00Z", source: "parity", namespace: "payments" },
    { eventType: "Normal", reason: "LiveNewest", message: "Newest scripted event", count: 1, lastSeen: "1m", lastSeenAt: "2026-06-29T10:02:00Z", source: "parity", namespace: "payments" },
];
export const LIVE_SCRIPTS = ["update", "rollout", "delete", "delete-mock-dev", "add", "ownership", "annotation-ownership", "reconnecting", "connected", "events", "events-overflow", "events-failed", "events-list-failed", "events-list-recovered", "events-watch-opening", "events-watch-refused", "events-watch-ready", "events-watch-stopped", "forbidden", "failed", "missed-delete"] as const;
type LiveScript = typeof LIVE_SCRIPTS[number];
type Watch = { id: string; opening: boolean; channel: Pick<StreamChannel<StreamMessage>, "onmessage">; context: string; unavailable?: boolean; keys?: ResourceWatchStart[]; kind?: string; name?: string; namespace?: string | null };
const watches = new Map<string, Watch>();
const watchStarts: ResourceWatchStart[] = [];
let serial = 0;
let changed = false;
let deleted = false;
// "delete-mock-dev" deletes payments-api from mock-dev only; other contexts keep theirs.
let deletedInMockDev = false;
// The "add" script creates a copy of payments-api whose name sorts between the payments Deployments.
let added = false;
const ADDED = "orders-api";
// A scripted rollout gives payments-api the "Rolling out" lifecycle, which shows activity.
let rolling = false;
// The "ownership" script moves checkout-worker to a Flux owner. "annotation-ownership" leaves it
// only an Argo CD name annotation, with no backend owner. Its ownerRef-only Pod follows either.
let reowned: "flux" | "annotation" | undefined;
const REOWNED = "checkout-worker";
const FLUX_OWNER = { provider: "flux", kind: "Kustomization", name: "platform", namespace: "flux-system", confidence: "inventory", provenance: "flux-kustomization-inventory", partial: false };
const ANNOTATION_APP = "checkout-legacy";
let events: ResourceEventSummary[] | undefined;
let eventsListFailed = false;
let eventWatchStart: "ready" | "opening" | "refused" = "ready";
let failed = false;
// Scripted changes so far; the mock list version is one higher, as in tests/common/live_data.rs.
let revision = 0;
// The list version that first shows the scripted change.
let changedAt: number | undefined;

/** The mock list version. A scripted change raises it, as a cluster write does. */
export function mockListVersion(): string { return String(revision + 1); }

/** The version the newest `kind` watch started at, or null when none started. */
export function lastWatchStart(kind: string): { resourceVersion?: string } | null {
    return watchStarts.findLast((start) => start.resourceKind.kind === kind) ?? null;
}

export function registerMockWatch(args: Omit<Watch, "id" | "opening" | "channel"> & { channel?: Pick<StreamChannel<StreamMessage>, "onmessage"> }): string {
    if (!args.channel) throw new Error("Mock watch requires a channel");
    if (args.name && eventWatchStart === "refused") throw new Error("Scripted Events watch start refused");
    if (args.context === "docker-desktop" && args.keys?.some((key) => key.resourceKind.plural)) {
        throw { kind: "notFound", message: "404 page not found" };
    }
    const channel = args.channel;
    const id = `mock-live-${++serial}`;
    const opening = Boolean(args.name) && eventWatchStart === "opening";
    watches.set(id, { ...args, channel, id, opening });
    watchStarts.push(...args.keys ?? []);
    if (opening) return id;
    // streams/watch.rs starts at the given list version, or at "0", which replays
    // every object. Either way it delivers a change made after that version.
    const replays = (start: ResourceWatchStart) => changedAt !== undefined
        && (start.resourceVersion === undefined || Number(start.resourceVersion) < changedAt);
    queueMicrotask(() => {
        // A failed context is unreachable, so its watch keeps reconnecting.
        if (args.unavailable) {
            channel.onmessage({ type: "status", streamId: id, status: "reconnecting", message: "Context unavailable" });
            return;
        }
        channel.onmessage({ type: "status", streamId: id, status: "connected", message: "Live updates connected" });
        if (!args.keys?.some((key) => key.resourceKind.kind === "Deployment" && replays(key))) return;
        const deletedHere = deleted || (deletedInMockDev && args.context === "mock-dev");
        if (changed || rolling || deletedHere) {
            channel.onmessage({ type: "resourceChanged", streamId: id, target: { cluster: args.context, kind: "Deployment", name: "payments-api", namespace: "payments" }, action: deletedHere ? "deleted" : "applied" });
        }
        if (added) {
            channel.onmessage({ type: "resourceChanged", streamId: id, target: { cluster: args.context, kind: "Deployment", name: ADDED, namespace: "payments" }, action: "applied" });
        }
        if (reowned) {
            channel.onmessage({ type: "resourceChanged", streamId: id, target: { cluster: args.context, kind: "Deployment", name: REOWNED, namespace: "payments" }, action: "applied" });
        }
    });
    return id;
}
export function stopMockWatch(id: string): boolean { return watches.delete(id); }
/** The watches that reach their cluster; an unavailable context's watch delivers nothing. */
function reachableWatches(): Watch[] { return [...watches.values()].filter((watch) => !watch.unavailable); }
export function emitMockKindChange(kind: string): void {
    for (const watch of reachableWatches()) {
        if (watch.keys?.some((key) => key.resourceKind.kind === kind)) {
            watch.channel.onmessage({ type: "resourceChanged", streamId: watch.id, target: { cluster: watch.context, kind }, action: "applied" });
        }
    }
}
export function liveResources(rows: ResourceSummary[]): ResourceSummary[] {
    if (failed) throw new Error("Scripted reload failure");
    const copy = added ? rows.find(target) : undefined;
    return rows.filter((row) => !((deleted || (deletedInMockDev && row.cluster === "mock-dev")) && target(row))).map((row): ResourceSummary => {
        if (reowned && row.kind === "Deployment" && row.namespace === "payments" && row.name === REOWNED) {
            return reowned === "flux" ? { ...row, gitOpsOwner: FLUX_OWNER } : { ...row, gitOpsOwner: undefined, argoApp: ANNOTATION_APP };
        }
        if (!target(row)) return row;
        if (rolling) return { ...row, status: "Rolling out" };
        return changed && row.healthAssessment ? { ...row, status: "Progressing", healthAssessment: { ...row.healthAssessment, state: "degraded" } } : row;
    }).concat(copy ? [{ ...copy, name: ADDED }] : []);
}
function target(row: ResourceSummary): boolean { return row.kind === "Deployment" && row.namespace === "payments" && row.name === "payments-api"; }
export function liveEvents(kind?: string, name?: string): ResourceEventSummary[] | undefined {
    if (kind !== "Deployment" || name !== "payments-api") return;
    if (eventsListFailed) throw new Error("Scripted Events list failure (bearer example-credential)");
    return events;
}
export function replayLiveData(script: LiveScript): void {
    switch (script) {
        case "events-watch-opening": eventWatchStart = "opening"; return;
        case "events-watch-refused": eventWatchStart = "refused"; return;
        case "events-watch-ready": eventWatchStart = "ready"; return;
    }
    // "missed-delete" deletes payments-api without a notification, as an event a lost watch never delivered.
    const missed = script === "missed-delete";
    const mockDevOnly = script === "delete-mock-dev";
    const reowning = script === "ownership" || script === "annotation-ownership";
    const rowChange = script === "update" || script === "rollout" || script === "delete" || mockDevOnly || script === "add" || reowning || missed;
    if (rowChange) mockTiming.invalidate("mock-dev");
    if (mockDevOnly) deletedInMockDev = true;
    if (script === "ownership") reowned = "flux";
    if (script === "annotation-ownership") reowned = "annotation";
    if (script === "add") added = true;
    if (script === "failed") failed = true;
    if (script === "connected") failed = false;
    if (script === "update") changed = true;
    if (script === "rollout") rolling = true;
    if (script === "delete" || missed) deleted = true;
    if (missed) {
        revision += 1;
        changedAt = revision + 1;
        return;
    }
    if (rowChange) {
        revision += 1;
        changedAt = revision + 1;
    }
    if (script === "events-list-failed" || script === "events-list-recovered") {
        eventsListFailed = script === "events-list-failed";
        if (!eventsListFailed) events = [];
        return;
    }
    const eventsChanged = script === "events" || script === "events-overflow";
    if (eventsChanged) eventsListFailed = false;
    if (script === "events") events = LIVE_EVENTS;
    if (script === "events-overflow") events = OVERFLOW_EVENTS;
    for (const watch of reachableWatches()) {
        const streamId = watch.id;
		if (script === "events-watch-stopped") {
			if (watch.name) {
				watch.opening = true;
				watch.channel.onmessage({ type: "stopped", streamId });
			}
			continue;
		}
		if (script === "events-failed") {
			if (watch.name) {
				watch.opening = true;
				watch.channel.onmessage({ type: "error", streamId, message: "Scripted Events watch failure" });
				watch.channel.onmessage({ type: "status", streamId, status: "reconnecting", message: "Retrying Events watch" });
			}
			continue;
		}
        if (script === "failed") {
            if (watch.name) watch.opening = true;
            watch.channel.onmessage({ type: "status", streamId, status: "reconnecting", message: "Scripted connection loss" });
        }
        if (script === "connected" || script === "reconnecting" || script === "forbidden") {
            if (watch.name) watch.opening = script !== "connected";
            watch.channel.onmessage({ type: "status", streamId, status: script, message: script });
        } else if (eventsChanged && !watch.opening && watch.name === "payments-api" && watch.kind === "Deployment") {
            watch.channel.onmessage({ type: "resourceEventsChanged", streamId, target: { cluster: watch.context, kind: "Deployment", name: watch.name, namespace: watch.namespace }, action: "applied" });
        } else if (!eventsChanged && (!mockDevOnly || watch.context === "mock-dev") && watch.keys?.some((key) => key.resourceKind.kind === "Deployment" && (!key.namespace || key.namespace === "payments"))) {
            watch.channel.onmessage({ type: "resourceChanged", streamId, target: { cluster: watch.context, kind: "Deployment", name: reowning ? REOWNED : script === "add" ? ADDED : "payments-api", namespace: "payments" }, action: script === "delete" || mockDevOnly ? "deleted" : "applied" });
        }
    }
}
