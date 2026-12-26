import {
	createStreamChannel,
	startResourceWatch,
} from "./tauri-streams";
import { createWatchAttempt, type ActiveWatch } from "./watch-attempt";
import type { TauriClient } from "./tauri-runtime";
import type { StreamMessage, WatchResourceKey } from "./types";
import { messageFromError } from "./error-redaction";

// Match the existing Argo inspection polling cadence while watches recover.
export const RESOURCE_RECOVERY_INTERVAL = 15_000;

export interface ResourceWatchState {
	catchingUp: boolean;
	status: "connecting" | "connected" | "partial" | "polling" | "reconnecting";
	message: string;
	error: string | null;
	reloadError?: string | null;
	warnings?: string[];
}

export function watchKeySignature(key: WatchResourceKey): string {
	const kind = key.resourceKind;
	return [kind.kind, kind.apiVersion ?? "", kind.plural ?? "", key.namespace ?? ""].join(":");
}

export interface ResourceScopeHandlers {
	onState: (state: ResourceWatchState) => void;
	onChange: (event: StreamMessage, key: WatchResourceKey) => void;
	reload: (keys?: WatchResourceKey[]) => Promise<void> | Promise<string[]>;
	readError?: () => string | null;
	/**
	 * The list version of the rows the view shows for `key`, read when its watch
	 * starts. Null holds the watch until those rows load, so it never starts past
	 * them. Undefined starts it without a version, which replays every object.
	 */
	startVersion?: (key: WatchResourceKey) => string | null | undefined;
}

export interface ResourceScopeObserver {
	/** Reconciles the watched keys: unchanged keys keep their streams. */
	update: (keys: WatchResourceKey[], handlers: ResourceScopeHandlers) => void;
	stop: () => void;
	checkReads: () => void;
}

type WatchPhase =
	| { kind: "idle" }
	| { kind: "waiting" }
	| { kind: "active"; watch: ActiveWatch }
	| { kind: "closed" };

type Connection =
	| { kind: "starting" | "connected"; error: null }
	| { kind: "lost"; error: string | null };

interface WatchRegistration {
	key: WatchResourceKey;
	phase: WatchPhase;
	connection: Connection;
	permissionWarning: string | null;
}

export function observeResourceScope({
	client,
	clusterContext,
	keys,
	kubeconfigEnvVar,
	openChannel = createStreamChannel,
	...initialHandlers
}: ResourceScopeHandlers & {
	client: TauriClient;
	clusterContext: string;
	keys: WatchResourceKey[];
	kubeconfigEnvVar?: string;
	openChannel?: typeof createStreamChannel;
}): ResourceScopeObserver {
	let handlers: ResourceScopeHandlers = initialHandlers;
	let disposed = false;
	let timer: ReturnType<typeof setTimeout> | undefined;
	let reloading = false;
	let needsCatchUp = false;
	let reloadFailure: { message: string; fullScope: boolean } | null = null;
	let reloadWarnings: string[] = [];
	// Bumped when update changes the key set, so reloads started for the old scope are discarded.
	let scopeGeneration = 0;
	const register = (key: WatchResourceKey): WatchRegistration => ({
		key,
		phase: { kind: "idle" },
		connection: { kind: "starting", error: null },
		permissionWarning: null,
	});
	let watches = keys.map(register);

	async function refresh(recoveryKeys?: WatchResourceKey[]) {
		if (disposed || reloading) return;
		reloading = true;
		const scope = scopeGeneration;
		try {
			const warnings = (await handlers.reload(recoveryKeys)) ?? [];
			// A reload for a scope that keys have since left would revive its warnings.
			if (scope === scopeGeneration) {
				reloadWarnings = warnings;
				reloadFailure = null;
			}
		} catch (error) {
			if (scope === scopeGeneration) {
				reloadFailure = { message: messageFromError(error), fullScope: recoveryKeys === undefined };
			}
		} finally {
			reloading = false;
			publish();
		}
	}
	function publish() {
		if (disposed) return;
		const available = watches.filter((watch) => !watch.permissionWarning);
		const disconnected = available.filter((watch) => watch.connection.kind !== "connected");
		const connected = disconnected.length === 0;
		const warnings = [...new Set([
			...watches.flatMap((watch) => watch.permissionWarning ? [watch.permissionWarning] : []),
			...reloadWarnings,
		])];
		// Watches that are still opening next to connected ones are starting, not recovering.
		const status = !connected
			? disconnected.some((watch) => watch.connection.kind === "lost") ? "reconnecting" : "connecting"
			: available.length === 0 ? "polling"
			: warnings.length ? "partial" : "connected";
		handlers.onState({
			status,
			catchingUp: needsCatchUp || reloading,
			message: status === "connecting" ? "Starting live updates"
				: status === "polling" ? "Watch access is unavailable. Readable resources refresh periodically."
				: status === "partial" ? "Live updates connected for permitted resources. Readable resources without watch access refresh periodically."
				: connected ? "Live updates connected" : "Reconnecting; periodically reloading this view",
			error: watches.find((watch) => watch.connection.error)?.connection.error ?? null,
			reloadError: reloadFailure?.message ?? handlers.readError?.() ?? null,
			warnings,
		});
		if (connected && needsCatchUp && !reloading) {
			needsCatchUp = false;
			void refresh();
		}
	}
	function start(watch: WatchRegistration) {
		if (disposed || (watch.phase.kind !== "idle" && watch.phase.kind !== "waiting") || watch.permissionWarning) return;
		const resourceVersion = handlers.startVersion?.(watch.key);
		if (resourceVersion === null) {
			watch.phase = { kind: "waiting" };
			return;
		}
		function lost(error = watch.connection.error) {
			watch.connection = { kind: "lost", error };
			needsCatchUp = true;
		}
		const attempt = createWatchAttempt(client, (event) => {
			if (disposed) return;
			if (event.type === "status") {
				watch.permissionWarning = event.status === "forbidden" ? event.message : null;
				if (event.status === "connected") watch.connection = { kind: "connected", error: null };
				else if (watch.permissionWarning) watch.connection = { kind: "starting", error: null };
				else lost();
			} else if (event.type === "error") {
				lost(event.message);
			} else if (event.type === "stopped") {
				watch.phase = { kind: "idle" };
				lost();
				attempt.watch.ended();
			} else if (event.type === "resourceChanged") {
				handlers.onChange(event, watch.key);
				// Only query updates (checkReads) and watch transitions change health.
				return;
			}
			publish();
		}, openChannel);
		watch.phase = { kind: "active", watch: attempt.watch };
		const key = resourceVersion === undefined ? watch.key : { ...watch.key, resourceVersion };
		attempt.start(
			(channel) => startResourceWatch(client, clusterContext, [key], channel, kubeconfigEnvVar),
			(error) => {
				watch.phase = { kind: "idle" };
				lost(messageFromError(error));
				publish();
			},
		);
	}
	function tick() {
		if (disposed) return;
		for (const watch of watches) start(watch);
		// A waiting watch has lost nothing: its rows have not loaded yet.
		if (watches.some((watch) => watch.connection.kind !== "connected" && !watch.permissionWarning && watch.phase.kind !== "waiting")) needsCatchUp = true;
		const readError = handlers.readError?.();
		if (needsCatchUp || readError || reloadFailure?.fullScope) {
			void refresh();
		} else {
			const recoveryKeys = watches.filter((watch) => watch.permissionWarning).map((watch) => watch.key);
			if (recoveryKeys.length) void refresh(recoveryKeys);
			else if (reloadFailure) void refresh();
		}
		timer = setTimeout(tick, RESOURCE_RECOVERY_INTERVAL);
	}
	handlers.onState({
		status: "connecting",
		catchingUp: false,
		message: "Starting live updates",
		error: null,
		reloadError: null,
	});
	for (const watch of watches) start(watch);
	timer = setTimeout(tick, RESOURCE_RECOVERY_INTERVAL);

	function close(watch: WatchRegistration) {
		const previous = watch.phase;
		watch.phase = { kind: "closed" };
		if (previous.kind === "active") previous.watch.close();
	}

	return {
		checkReads: publish,
		update(nextKeys, nextHandlers) {
			if (disposed) return;
			handlers = nextHandlers;
			const wanted = new Map(nextKeys.map((key) => [watchKeySignature(key), key]));
			const kept: WatchRegistration[] = [];
			for (const watch of watches) {
				const signature = watchKeySignature(watch.key);
				if (wanted.delete(signature)) kept.push(watch);
				else close(watch);
			}
			const added = [...wanted.values()].map(register);
			if (added.length > 0 || kept.length < watches.length) {
				// Reload results describe the old scope; the next recovery tick re-derives them.
				scopeGeneration += 1;
				reloadWarnings = [];
				reloadFailure = null;
			}
			watches = [...kept, ...added];
			const resumed = kept.filter((watch) => watch.phase.kind === "waiting");
			for (const watch of [...resumed, ...added]) start(watch);
			if (added.length === 0 && !resumed.some((watch) => watch.phase.kind === "active")) {
				publish();
				return;
			}
			handlers.onState({
				status: "connecting",
				catchingUp: needsCatchUp || reloading,
				message: "Starting live updates",
				error: null,
				reloadError: reloadFailure?.message ?? null,
				warnings: [...new Set(kept.flatMap((watch) => watch.permissionWarning ? [watch.permissionWarning] : []))],
			});
		},
		stop() {
			disposed = true;
			if (timer) clearTimeout(timer);
			for (const watch of watches) close(watch);
		},
	};
}
