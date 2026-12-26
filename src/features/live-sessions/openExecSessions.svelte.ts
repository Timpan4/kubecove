import { SvelteMap } from "svelte/reactivity";
import { createContext } from "svelte";
import type { ExecStart } from "./execReview";

// Exec sessions live only while their tab in the session dock stays open. The dock
// registers them here so actions that leave the workspace scope can ask first, and
// the Live sessions view can bring a session's tab back into view.
export interface OpenExecSession {
	/** Unique per start, including restarts in an existing tab. */
	startKey: ExecStart;
	id: string | null;
	podName: string;
	container: string;
	command: readonly string[];
	/** Joined to a debug container's own shell, which a stop leaves running. */
	attach?: boolean;
}

interface OpenExecTab {
	sessions: () => OpenExecSession[];
	show: (sessionId: string) => void;
	/** Resolves false when any session could not be stopped. */
	stopAll: () => Promise<boolean>;
}

interface StopPrompt {
	sessions: OpenExecSession[];
	title: string;
	workspaceChange: boolean;
	resolve: (stop: boolean) => void;
}

const openTabs = new SvelteMap<symbol, OpenExecTab>();
let stopPrompt = $state<StopPrompt | null>(null);
let stopping: Promise<boolean> | null = null;
export const [getSessionStopErrorReporter, setSessionStopErrorReporter] = createContext<(error: Error) => void>();

export function execStopError(): Error {
	return new Error("Could not stop all exec sessions. Check the open terminals and try again.");
}

// A second destination waits for the approved stops, then reads its own inventory.
export function pendingExecStop() {
	return stopping;
}

export function registerOpenExecSessions(tab: OpenExecTab): () => void {
	const key = Symbol("exec-tab");
	openTabs.set(key, tab);
	return () => openTabs.delete(key);
}

export function openExecSessions(): OpenExecSession[] {
	return [...openTabs.values()].flatMap((tab) => tab.sessions());
}

export function showOpenExecSession(sessionId: string): void {
	for (const tab of openTabs.values()) {
		if (tab.sessions().some((session) => session.id === sessionId)) {
			tab.show(sessionId);
			return;
		}
	}
}

export function hasOpenExecSessions(): boolean {
	return openExecSessions().length > 0;
}

/**
 * Resolves true when no exec session is open. Otherwise asks first; on agreement
 * every open session is stopped before resolving, so chained leave actions do not
 * prompt twice. Resolves false when a stop fails, keeping the workspace open
 * where that session's tab shows the error.
 */
export async function confirmStoppingExecSessions(
	current: () => boolean = () => true,
	onFailure?: (error: Error) => void,
): Promise<boolean> {
	function check(stopped: boolean) {
		if (!stopped) onFailure?.(execStopError());
		return stopped;
	}
	if (stopping && !check(await stopping)) return false;
	if (!current()) return false;
	const sessions = openExecSessions();
	if (sessions.length === 0) return true;
	if (!(await askToStopSessions(sessions, 0, sessions.length, false))) return false;
	if (!current()) return false;
	return check(await stopOpenExecSessions(sessions));
}

export function askToStopSessions(
	sessions: OpenExecSession[],
	forwards: number,
	execs: number,
	workspaceChange: boolean,
): Promise<boolean> {
	const items: string[] = [];
	if (forwards) items.push(`${forwards} port ${forwards === 1 ? "forward" : "forwards"}`);
	if (execs) items.push(`${execs} exec ${execs === 1 ? "session" : "sessions"}`);
	stopPrompt?.resolve(false);
	return new Promise((resolve) => {
		stopPrompt = { sessions, title: `Stop ${items.join(" and ")}?`, workspaceChange, resolve };
	});
}

export function coversExecStarts(reviewed: OpenExecSession[], current: OpenExecSession[]): boolean {
	const allowed = new Map(reviewed.map((session) => [session.startKey, session.id ?? session.startKey.id]));
	return current.every(({ startKey, id }) => {
		const previous = allowed.get(startKey);
		return previous === null || previous === id;
	});
}

// A rejected stop must not release navigation while a sibling is still stopping.
export async function stopExecGroup<T>(items: T[], stop: (item: T) => Promise<boolean> | boolean): Promise<boolean> {
	const results = await Promise.allSettled(items.map(async (item) => stop(item)));
	return results.every((result) => result.status === "fulfilled" && result.value);
}

export async function stopOpenExecSessions(reviewed: OpenExecSession[]): Promise<boolean> {
	if (stopping || !coversExecStarts(reviewed, openExecSessions())) return false;
	try {
		stopping = stopExecGroup([...openTabs.values()], (tab) => tab.stopAll());
		// New starts block this destination, but do not turn completed stops into failures for other waiters.
		return (await stopping) && !hasOpenExecSessions();
	} finally {
		stopping = null;
	}
}

export const pendingStopPrompt = {
	get current() {
		return stopPrompt;
	},
};

export function answerStopPrompt(stop: boolean): void {
	const prompt = stopPrompt;
	stopPrompt = null;
	prompt?.resolve(stop);
}
