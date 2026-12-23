import { QueryClient, QueryObserver } from "@tanstack/svelte-query";
import { mount, unmount } from "svelte";
import { buildResourceDetailReadSpec } from "@/features/resource-detail/resourceDetailReadSpec";
import { resources } from "@/lib/tauri-dev-mock-data";
import type { FluxAutomationTarget } from "@/lib/flux-automation-types";
import { fluxAutomationRow } from "@/lib/tauri-dev-mock-flux-automation";
import { createDevMockTauriClient } from "@/lib/tauri-dev-mocks";
import { createMockTauriClient } from "@/lib/tauri-runtime";
import { getSettingsSnapshot } from "@/lib/settings-store";
import { queryKeys } from "@/lib/queryKeys";
import type { ResourceDetailsFull, ResourceEventSummary, StreamMessage } from "@/lib/types";
import ResourceDetailWatchHarness from "./ResourceDetailWatchHarness.svelte";

function deferred<T>() {
	let resolve!: (value: T) => void;
	const promise = new Promise<T>((done) => { resolve = done; });
	return { promise, resolve };
}

// Failure modes: a watch joins a pre-change read and clears its invalidation,
// or an exact events filter misses the component's UID-suffixed query key.
// A disabled Argo inspector can keep fetching after a tab switch. Counting it
// as an active read requeues details every 250 ms although invalidation never
// waits for that request. One watch must cause only one details refresh.
export async function resourceDetailWatchRegression(disabledArgo = false, reconnect = false, failCatchUp = false) {
	const pod = resources.find((row) => row.kind === "Pod");
	if (!pod) throw new Error("Pod fixture is missing");
	const resource = disabledArgo ? { ...pod, kind: "Application", group: "argoproj.io" } : pod;
	const base = createDevMockTauriClient();
	const details = await base.invoke<ResourceDetailsFull>("get_resource_details", {
		kind: resource.kind, name: resource.name, namespace: resource.namespace,
	});
	const events = await base.invoke<ResourceEventSummary[]>("list_resource_events", {
		kind: resource.kind, name: resource.name, namespace: resource.namespace,
	});
	if (events.length === 0) throw new Error("Event fixture is missing");
	const oldDetails = deferred<ResourceDetailsFull>();
	const oldEvents = deferred<ResourceEventSummary[]>();
	const detailsStarted = deferred<void>();
	const eventsStarted = deferred<void>();
	const resourceWatch = deferred<{ onmessage: (event: StreamMessage) => void }>();
	const eventsWatch = deferred<{ onmessage: (event: StreamMessage) => void }>();
	let detailReads = 0;
	let eventReads = 0;
	const client = createMockTauriClient({
		get_resource_details: () => {
			detailReads++;
			detailsStarted.resolve();
			if (failCatchUp && detailReads === 2) throw new Error("Reconnect GET temporarily unavailable");
			return detailReads === 1 ? oldDetails.promise : {
				...details, metadata: { ...details.metadata, watchRevision: "new" },
			};
		},
		list_resource_events: () => {
			eventReads++;
			eventsStarted.resolve();
			return eventReads === 1 ? oldEvents.promise : [];
		},
		start_resource_watch: ({ channel }: { channel: { onmessage: (event: StreamMessage) => void } }) => {
			resourceWatch.resolve(channel);
			return "detail-watch";
		},
		start_resource_event_watch: ({ channel }: { channel: { onmessage: (event: StreamMessage) => void } }) => {
			eventsWatch.resolve(channel);
			return "events-watch";
		},
		stop_stream: true,
		cancel_backend_requests: { cancelled: 0 },
	});
	const queryClient = new QueryClient();
	const inspectorRead = deferred<null>();
	const inspectorOptions = {
		queryKey: queryKeys.argoWorkspaceInspector(
			resource.cluster, "watch-regression", resource.name, resource.namespace,
			String(details.metadata.uid ?? ""),
			true, "kubernetes",
		),
		queryFn: () => inspectorRead.promise,
		enabled: true,
	};
	const inspector = new QueryObserver(queryClient, inspectorOptions);
	const stopInspector = disabledArgo ? inspector.subscribe(() => {}) : () => {};
	// Model a mounted inspector becoming disabled while its request is pending.
	inspector.setOptions({ ...inspectorOptions, enabled: false });
	const settings = getSettingsSnapshot();
	const spec = buildResourceDetailReadSpec(resource, undefined, settings.yamlViewModeDefault, settings.yamlEncodingDefault);
	const freshDetails = deferred<void>();
	const freshEvents = deferred<void>();
	const stop = queryClient.getQueryCache().subscribe(({ query }) => {
		if (query.queryKey[0] === "resource-details" &&
			queryClient.getQueryData<ResourceDetailsFull>(spec.detailsQueryKey)?.metadata.watchRevision === "new") {
			freshDetails.resolve();
		}
		if (query.queryKey[0] === "resource-events" && eventReads > 1 && query.state.fetchStatus === "idle") {
			freshEvents.resolve();
		}
	});
	const target = document.createElement("div");
	document.body.append(target);
	const component = mount(ResourceDetailWatchHarness, { target, props: {
		queryClient, client, resource,
		workspaceReadContext: {
			workspaceId: "watch-regression", clusterContext: resource.cluster,
			namespaceScope: [], sourceReady: true, sourceError: null,
			showKubeconfigSourceLabels: false,
		},
	} });
	try {
		await detailsStarted.promise;
		const resourceChannel = await resourceWatch.promise;
		if (reconnect) {
			resourceChannel.onmessage({ type: "error", streamId: "detail-watch", message: "Watch interrupted" });
			resourceChannel.onmessage({ type: "status", streamId: "detail-watch", status: "connected", message: "Connected" });
		} else resourceChannel.onmessage({ type: "resourceChanged", streamId: "detail-watch", action: "modified", target: {
			cluster: resource.cluster, kind: resource.kind, name: resource.name, namespace: resource.namespace,
		} });
		oldDetails.resolve(details);
		await freshDetails.promise;
		await eventsStarted.promise;
		const eventsChannel = await eventsWatch.promise;
		if (reconnect) {
			eventsChannel.onmessage({ type: "error", streamId: "events-watch", message: "Watch interrupted" });
			eventsChannel.onmessage({ type: "status", streamId: "events-watch", status: "connected", message: "Connected" });
		} else eventsChannel.onmessage({ type: "resourceEventsChanged", streamId: "events-watch", action: "modified", target: {
			cluster: resource.cluster, kind: resource.kind, name: resource.name, namespace: resource.namespace,
		} });
		oldEvents.resolve(events);
		await freshEvents.promise;
		const uid = details.metadata.uid;
		const eventsKey = queryKeys.resourceEvents(resource, undefined, String(uid) === uid ? uid : undefined);
		if (queryClient.getQueryData<ResourceEventSummary[]>(eventsKey)?.length !== 0) {
			throw new Error("Events retained the pre-change snapshot");
		}
		if (disabledArgo) {
			// Observe two throttle intervals so a queued repeat has time to run.
			await new Promise((resolve) => setTimeout(resolve, 2 * 250));
			if (queryClient.isFetching({ queryKey: inspectorOptions.queryKey }) !== 1 ||
				queryClient.isFetching({ queryKey: inspectorOptions.queryKey, type: "active" }) !== 0) {
				throw new Error("Inspector must remain disabled and fetching throughout the check");
			}
			if (detailReads !== 2) throw new Error(`Disabled inspector caused repeated details reads: ${detailReads}`);
		}
		return { detailReads, eventReads, details: "new", events: [] };
	} finally {
		await unmount(component);
		stopInspector();
		inspectorRead.resolve(null);
		stop();
		queryClient.clear();
		target.remove();
	}
}

// Failure modes: details cached for a deleted object make its live successor read as
// replaced, or an object that really was replaced is no longer reported. A Flux path is
// read for the cached or the live object instead of the opened one.
export async function resourceDetailCachedUidRegression(liveUid: string, imagePolicy = false) {
	const row = imagePolicy ? fluxAutomationRow("ImagePolicy", "payments-api") : resources.find((item) => item.kind === "Pod");
	if (!row) throw new Error("Resource fixture is missing");
	const resource = { ...row, uid: "opened-uid" };
	const base = createDevMockTauriClient();
	const tracedUids: (string | undefined)[] = [];
	const details = await base.invoke<ResourceDetailsFull>("get_resource_details", {
		kind: resource.kind, name: resource.name, namespace: resource.namespace,
	});
	const withUid = (uid: string): ResourceDetailsFull =>
		({ ...details, summary: { ...details.summary, uid }, metadata: { ...details.metadata, uid } });
	const read = deferred<ResourceDetailsFull>();
	let detailReads = 0;
	const client = createMockTauriClient({
		get_resource_details: () => {
			detailReads++;
			return read.promise;
		},
		get_flux_automation_trace: (args: { target: FluxAutomationTarget }) => {
			tracedUids.push(args.target.uid);
			return base.invoke("get_flux_automation_trace", args);
		},
		list_resource_events: [],
		start_resource_watch: "detail-watch",
		start_resource_event_watch: "events-watch",
		stop_stream: true,
		cancel_backend_requests: { cancelled: 0 },
	});
	const queryClient = new QueryClient();
	const settings = getSettingsSnapshot();
	const spec = buildResourceDetailReadSpec(resource, undefined, settings.yamlViewModeDefault, settings.yamlEncodingDefault);
	queryClient.setQueryData(spec.detailsQueryKey, withUid("deleted-uid"), { updatedAt: Date.now() - 1_000 });
	const target = document.createElement("div");
	document.body.append(target);
	const component = mount(ResourceDetailWatchHarness, { target, props: {
		queryClient, client, resource, compareRows: [], onInspect: () => {},
		workspaceReadContext: {
			workspaceId: "cached-uid-regression", clusterContext: resource.cluster,
			namespaceScope: [], sourceReady: true, sourceError: null,
			showKubeconfigSourceLabels: false,
		},
	} });
	const settle = () => new Promise((resolve) => setTimeout(resolve, 100));
	const notice = () => /Opened UID \S+, live UID [\w-]+/.exec(target.textContent ?? "")?.[0] ?? null;
	try {
		await settle();
		const cached = notice();
		read.resolve(withUid(liveUid));
		await settle();
		return { cached, read: notice(), detailReads, ...(imagePolicy && { tracedUids }) };
	} finally {
		await unmount(component);
		queryClient.clear();
		target.remove();
	}
}
