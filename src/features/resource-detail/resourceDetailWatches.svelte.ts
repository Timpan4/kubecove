import { createWatchAttempt, type ActiveWatch } from "@/lib/watch-attempt";
import type { QueryClient } from "@tanstack/svelte-query";
import type { StreamMessage } from "@/lib/types";
import { createLiveReadRefresh, createReadRefresh } from "@/lib/live-view-refresh";
import { queryMatchers, type QueryMatch } from "@/lib/queryKeys";
import { isTransientQueryError } from "@/lib/query-retry";
import { RESOURCE_RECOVERY_INTERVAL } from "@/lib/resource-watch";
import { untrack } from "svelte";
import type { WatchedResource, WatchState } from "@/features/rollout-diagnosis";
import type { ResourceDetailReadSpec } from "./resourceDetailReadSpec";
import { diagnosticLog } from "@/lib/diagnostics";
import { messageFromError } from "@/lib/error-redaction";
import {
	startResourceEventWatch,
	startResourceWatch,
	type TauriClient,
} from "@/lib/tauri";

type EventWatch = Pick<ResourceDetailReadSpec, "eventWatch" | "eventsQueryKey">;

export function resourceDetailWatches(
	getClient: () => TauriClient,
	queryClient: QueryClient,
	resourceWatch: () => {
		resource: WatchedResource;
		watchKey: ResourceDetailReadSpec["resourceWatchKey"];
		detailsQueryKey: ResourceDetailReadSpec["detailsQueryKey"];
		/** Prefixes of the delivery, profile and Flux operation reads. */
		relatedQueryKeys: readonly (readonly unknown[])[];
		argoReads: QueryMatch | null;
		source: string | undefined;
	} | null,
	eventWatch: () => { key: string; source: string | undefined; read: EventWatch } | null,
	onResourceRefresh: () => void,
	rollout: { queryKey: () => readonly unknown[] | null; onWatch: (resource: WatchedResource, state: WatchState, message?: string) => void },
) {
	let realtimeWatchError = $state<string | null>(null);
	let realtimeEventsWatchError = $state<string | null>(null);
	let eventsWatchPhase = $state<"opening" | "connected" | "recovering">("opening");
	$effect(() => {
		const watch = resourceWatch();
		if (!watch) return;
		const client = getClient();
		const { resource, watchKey, detailsQueryKey, relatedQueryKeys, argoReads, source } = watch;
		let needsCatchUp = false;
		const details = queryMatchers.exact(detailsQueryKey);
		const related = relatedQueryKeys.map((key) => queryMatchers.prefix(key));
		const reads: QueryMatch = (query) => details(query) || related.some((matches) => matches(query)) || argoReads?.(query) === true;
		const refresh = createLiveReadRefresh(queryClient, reads, onResourceRefresh);
		const rolloutKey = rollout.queryKey();
		// Its own refresh: a failed rollout read must not repeat the reads above.
		const rolloutRefresh = rolloutKey && createReadRefresh(queryClient, () => ({ match: queryMatchers.exact(rolloutKey) }));
		// The history follows a rollout. Another kind's watch says nothing about it.
		const watchChanged = (state: WatchState, message?: string) => {
			if (rolloutKey) untrack(() => rollout.onWatch(resource, state, message));
		};
		watchChanged("opening");
		const attempt = createWatchAttempt(client, (event) => {
			if (event.type === "error") {
				realtimeWatchError = messageFromError(event.message);
				needsCatchUp = true;
				watchChanged("lost");
				return;
			}
			if (event.type === "status") {
				if (event.status === "connected") {
					realtimeWatchError = null;
					watchChanged("connected");
					if (needsCatchUp) {
						needsCatchUp = false;
						refresh.notify();
						rolloutRefresh?.notify();
					}
				} else {
					needsCatchUp = true;
					if (event.status === "forbidden") watchChanged("unavailable", messageFromError(event.message));
					else watchChanged("lost");
				}
				return;
			}
			if (event.type === "stopped") {
				watchChanged("unavailable", "The watch stopped.");
				return;
			}
			if (event.type !== "resourceChanged") return;
			if (event.target.name && event.target.name !== resource.name) return;
			if (
				resource.namespace &&
				event.target.namespace &&
				event.target.namespace !== resource.namespace
			) {
				return;
			}
			refresh.notify();
			rolloutRefresh?.notify();
		});
		attempt.start(
			(channel) => startResourceWatch(client, resource.cluster, [watchKey], channel, source),
			(cause) => {
				realtimeWatchError = messageFromError(cause);
				watchChanged("unavailable", realtimeWatchError);
			},
		);
		return () => {
			refresh.dispose();
			rolloutRefresh?.dispose();
			attempt.watch.close();
		};
	});

	$effect(() => {
		const watch = eventWatch();
		if (!watch) return;
		const client = getClient();
		const { source, key: scope, read: { eventsQueryKey, eventWatch: target } } = watch;
		type Subscription =
			| { kind: "active"; watch: ActiveWatch }
			| { kind: "retry"; timer: ReturnType<typeof setTimeout> }
			| { kind: "failed" };
		let subscription: Subscription;
		function retry() {
			subscription = { kind: "retry", timer: setTimeout(connect, RESOURCE_RECOVERY_INTERVAL) };
		}
		const refresh = createLiveReadRefresh(queryClient, queryMatchers.prefix(eventsQueryKey));
		diagnosticLog("detail.events.watch", { key: scope });
		eventsWatchPhase = "opening";
		realtimeEventsWatchError = null;
		function receive(event: StreamMessage) {
			if (event.type === "error") {
				realtimeEventsWatchError = messageFromError(event.message);
				eventsWatchPhase = "recovering";
				return;
			}
			if (event.type === "status") {
				if (event.status === "connected") {
					realtimeEventsWatchError = null;
					const needsCatchUp = eventsWatchPhase !== "connected";
					eventsWatchPhase = "connected";
					if (needsCatchUp) refresh.notify();
				} else eventsWatchPhase = "recovering";
				return;
			}
			if (event.type === "stopped") {
				if (subscription.kind === "active") subscription.watch.close();
				eventsWatchPhase = "recovering";
				retry();
				return;
			}
			if (event.type === "resourceEventsChanged") refresh.notify();
		}
		function connect() {
			const attempt = createWatchAttempt(client, receive);
			subscription = { kind: "active", watch: attempt.watch };
			attempt.start(
				(channel) => startResourceEventWatch(client, target.cluster, target.kind, target.name, target.namespace, channel, source),
				(cause) => {
					realtimeEventsWatchError = messageFromError(cause);
					eventsWatchPhase = "recovering";
					if (isTransientQueryError(cause)) retry();
					else subscription = { kind: "failed" };
				},
			);
		}
		connect();
		return () => {
			if (subscription.kind === "retry") clearTimeout(subscription.timer);
			refresh.dispose();
			if (subscription.kind === "active") subscription.watch.close();
		};
	});

	return {
		get resourceError() { return realtimeWatchError; },
		get eventsError() { return realtimeEventsWatchError; },
		get eventsConnected() { return eventsWatchPhase === "connected"; },
	};
}
