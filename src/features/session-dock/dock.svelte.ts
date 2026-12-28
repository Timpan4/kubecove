import type { QueryClient } from "@tanstack/svelte-query";
import { ExecStart } from "@/features/live-sessions/execReview";
import { registerOpenExecSessions, stopExecGroup } from "@/features/live-sessions/openExecSessions.svelte";
import type { LogSession } from "@/features/resource-detail/logSession.svelte";
import type { PodExecSessionStatus, ResourceSummary } from "@/lib/types";
import { DOCK_DEFAULT_SIZE } from "./dockSize";
import { type PodState, readPodState } from "./podIdentity";

/** What a mounted terminal lets the dock do with its session. */
interface TerminalControls {
	clear: () => void;
	focus: () => void;
	restart: () => void;
	stop: () => Promise<boolean>;
}

export interface ExecDockTab {
	key: number;
	startKey: ExecStart;
	/** The exact Pod the session started in. A tab never moves to another one. */
	resource: ResourceSummary;
	podUid?: string;
	kubeconfigSourceKey?: string;
	container: string;
	/** Empty when attached. */
	command: string[];
	/** Joined to the running shell of the debug container `container`. */
	attach?: boolean;
	sessionId: string | null;
	status: PodExecSessionStatus | "stopped";
	/** Checked once the session ended. Null means not checked yet. */
	podState: PodState | null;
}

/** A log stream the detail panel handed over. The dock now owns and disposes it. */
export interface LogDockTab {
	key: number;
	session: LogSession;
	kubeconfigSourceKey?: string;
	/** Checked for a Pod once its stream ended. Null means not checked yet. */
	podState: PodState | null;
}

export type ExecDockStart = Pick<ExecDockTab, "resource" | "podUid" | "kubeconfigSourceKey" | "container" | "command" | "attach">;

// A tab keeps its session id after a failed stop, so it still offers Stop then.
export function hasSession(tab: ExecDockTab): boolean {
	return (
		tab.sessionId !== null ||
		tab.status === "starting" ||
		tab.status === "connecting" ||
		tab.status === "running"
	);
}

/**
 * The open workspace's sessions. The dock owns them, so they outlive the detail panel
 * and page that started them. Nothing here is persisted: a reload starts empty.
 */
class SessionDockState {
	tabs = $state<ExecDockTab[]>([]);
	/** Shown after the exec tabs. */
	logs = $state<LogDockTab[]>([]);
	// The workspace owns the terminal even when the inspector displays it.
	inlineHost = $state.raw<HTMLElement | null>(null);
	activeKey = $state<number | null>(null);
	collapsed = $state(false);
	/** Percent of the window height. */
	size = $state(DOCK_DEFAULT_SIZE);
	/** Tabs whose stop belongs to an approved leave until it settles. */
	stoppingForLeave = $state.raw<ReadonlySet<number>>(new Set());
	/** A tab that takes focus once it renders. */
	focusKey = $state<number | null>(null);
	readonly terminals = $state<Record<number, TerminalControls | undefined>>({});
	#nextKey = 0;

	get active(): ExecDockTab | null {
		return this.tabs.find((tab) => tab.key === this.activeKey) ?? null;
	}

	get activeLogs(): LogDockTab | null {
		return this.logs.find((tab) => tab.key === this.activeKey) ?? null;
	}

	get empty(): boolean {
		return this.tabs.length === 0 && this.logs.length === 0;
	}

	logsFor(target: ResourceSummary, podUid: string | undefined): LogDockTab[] {
		return this.logs.filter(({ session }) => {
			const { resource } = session.source;
			if (target.kind === "Pod" && podUid && session.startedUid !== podUid) return false;
			return resource.cluster === target.cluster && resource.kind === target.kind &&
				resource.namespace === target.namespace && resource.name === target.name;
		});
	}

	/** Takes over a running stream. A later start reads the Pod first and needs the same UID. */
	adoptLogs(session: LogSession, queryClient: QueryClient) {
		const key = this.#nextKey++;
		const { client, resource, kubeconfigSourceKey } = session.source;
		session.pin(async () => {
			const state = await readPodState(client, queryClient, { resource, podUid: session.startedUid, kubeconfigSourceKey });
			const tab = this.logs.find((candidate) => candidate.key === key);
			if (tab) tab.podState = state === "current" ? null : state;
			return state === "current" ? null : "The stream was not started.";
		});
		this.logs.push({ key, session, kubeconfigSourceKey, podState: null });
		this.show(key);
		this.focusKey = key;
	}

	startExec(start: ExecDockStart) {
		const key = this.#nextKey++;
		this.tabs.push({ ...start, key, startKey: new ExecStart(), sessionId: null, status: "starting", podState: null });
		this.show(key);
	}

	show(key: number) {
		this.activeKey = key;
		this.collapsed = false;
	}

	/** Removing the tab unmounts its terminal, which stops the session. */
	close(key: number) {
		const strip = [...this.tabs, ...this.logs];
		const index = strip.findIndex((tab) => tab.key === key);
		if (index === -1) return;
		if (this.activeKey === key) this.activeKey = (strip[index + 1] ?? strip[index - 1])?.key ?? null;
		if (index < this.tabs.length) {
			this.tabs.splice(index, 1);
			delete this.terminals[key];
			return;
		}
		const [closed] = this.logs.splice(index - this.tabs.length, 1);
		closed.session.dispose();
	}

	/**
	 * Closes the tabs of another kubeconfig source. A tab opened while the source could not be
	 * read has no key, so it belongs to the first one that arrives.
	 */
	keepSource(source: string | undefined) {
		for (const tab of [...this.tabs, ...this.logs]) {
			tab.kubeconfigSourceKey ??= source;
			if (tab.kubeconfigSourceKey !== source) this.close(tab.key);
		}
	}

	clear() {
		for (const { key } of [...this.tabs, ...this.logs]) this.close(key);
		this.collapsed = false;
	}

	restart(tab: ExecDockTab) {
		const terminal = this.terminals[tab.key];
		if (!terminal || hasSession(tab)) return;
		tab.startKey = new ExecStart();
		tab.status = "starting";
		tab.podState = null;
		terminal.restart();
	}

	async stop(tab: ExecDockTab): Promise<boolean> {
		const terminal = this.terminals[tab.key];
		if (terminal) return terminal.stop();
		// The terminal has not mounted, so nothing started yet.
		this.close(tab.key);
		return true;
	}
}

export const sessionDock = new SessionDockState();

registerOpenExecSessions({
	sessions: () =>
		sessionDock.tabs.filter(hasSession).map((tab) => ({
			startKey: tab.startKey,
			id: tab.sessionId,
			podName: tab.resource.name,
			container: tab.container,
			command: tab.command,
			attach: tab.attach,
		})),
	show: (sessionId) => {
		const tab = sessionDock.tabs.find((candidate) => candidate.sessionId === sessionId);
		if (tab) sessionDock.show(tab.key);
	},
	stopAll: async () => {
		const reviewed = sessionDock.tabs.filter(hasSession);
		sessionDock.stoppingForLeave = new Set(reviewed.map((tab) => tab.key));
		try {
			return await stopExecGroup(reviewed, (tab) => sessionDock.stop(tab));
		} finally {
			sessionDock.stoppingForLeave = new Set();
		}
	},
});
