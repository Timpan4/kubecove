import { messageFromError } from "@/lib/error-redaction";
import type { PlanFailurePolicy, PlanPreview, PlanRun } from "@/lib/plans-types";
import { isAppError, type TauriClient } from "@/lib/tauri";
import { getPlanRun, listPlanRuns, startPlan, stopPlanRun } from "@/lib/tauri-plans";
import { isActiveRun } from "./plan-model";

// ADR 0045: one review, at most one start, then the run that the backend session owns. This side only
// reads the run. A lost answer is looked up in the session's runs and never sent again.

export type PlanPhase =
	| "checking"
	| "ready"
	/** The review or the start was refused. Nothing was started. */
	| "failed"
	| "starting"
	/** The answer to the start was lost, and no run shows that it arrived. */
	| "unknown"
	| "running"
	| "finished"
	/** The backend no longer has the run, so its open items have no known result. */
	| "lost";

export interface PlanView {
	phase: PlanPhase;
	open: boolean;
	onFailure: PlanFailurePolicy;
	preview: PlanPreview | null;
	run: PlanRun | null;
	error: string | null;
	/** A stop was sent and not answered yet. */
	stopping: boolean;
	/** The run could not be read several times, so the polling ended. */
	paused: boolean;
}

export type PlanRead = (onFailure: PlanFailurePolicy) => Promise<PlanPreview>;

export interface PlanSessionOptions {
	client: TauriClient;
	onStarted?: (run: PlanRun) => void;
	/** The run ended, or it was lost. Objects may have changed in both cases. */
	onFinished?: (run: PlanRun) => void;
	wait?: (milliseconds: number) => Promise<void>;
}

interface Attempt {
	view: PlanView;
	read: PlanRead | null;
	/** Runs that existed before the start, so an earlier run with the same input is not taken for this one. */
	known: ReadonlySet<string>;
	/** What the backend answered when it refused the start. */
	refusal: string | null;
	polling: boolean;
	/** The shown error is about reading the run, so the next read that works removes it. */
	readFailed: boolean;
}

export type PlanSession = ReturnType<typeof createPlanSession>;

const POLL_INTERVAL = 1_000;
export const MAX_READ_FAILURES = 5;
const START_LOST = "The answer was lost, so this Plan may or may not have started. KubeCove does not start it again. Check again, and check the objects before you start a new review.";
const RUN_LOST = "KubeCove no longer has this run, so the result of its open objects is not known. Check them before you start a new review.";

const pause = (milliseconds: number) => new Promise<void>((resolve) => setTimeout(resolve, milliseconds));
const progress = ({ state }: PlanRun) => (state === "running" ? 0 : state === "stopping" ? 1 : 2);

export function createPlanSession({ client, onStarted, onFinished, wait = pause }: PlanSessionOptions) {
	const listeners = new Set<(view: PlanView | null) => void>();
	let active: Attempt | null = null;
	/** Changes with every reset and review, so an answer that comes too late finds another number. */
	let generation = 0;

	function publish() {
		for (const listener of listeners) listener(active?.view ?? null);
	}
	function update(attempt: Attempt, view: Partial<PlanView>) {
		if (active !== attempt) return;
		attempt.view = { ...attempt.view, ...view };
		publish();
	}
	function begin(view: Partial<PlanView>, read: PlanRead | null): Attempt {
		generation += 1;
		active = {
			view: { phase: "checking", open: true, onFailure: "stop", preview: null, run: null, error: null, stopping: false, paused: false, ...view },
			read, known: new Set(), refusal: null, polling: false, readFailed: false,
		};
		publish();
		return active;
	}
	/** This session has a run, or may have one. */
	const isBusy = () => active !== null && ["starting", "running"].includes(active.view.phase);

	/** Shows what was read. A read that is older than a stop never takes the stop back. */
	function follow(attempt: Attempt, answer: PlanRun) {
		if (active !== attempt) return;
		const shown = attempt.view.run;
		const run = shown && progress(answer) < progress(shown) ? shown : answer;
		const running = isActiveRun(run);
		update(attempt, { phase: running ? "running" : "finished", run, error: running ? attempt.view.error : null, paused: false });
		if (running) void poll(attempt);
		else onFinished?.(run);
	}

	async function poll(attempt: Attempt) {
		if (attempt.polling) return;
		attempt.polling = true;
		let failures = 0;
		try {
			while (active === attempt && attempt.view.phase === "running" && attempt.view.run) {
				await wait(POLL_INTERVAL * 2 ** failures);
				if (active !== attempt || attempt.view.phase !== "running") return;
				const { runId } = attempt.view.run;
				const error = await readRun(attempt, runId);
				if (error === null) {
					failures = 0;
					continue;
				}
				failures += 1;
				attempt.readFailed = true;
				update(attempt, { error, paused: failures >= MAX_READ_FAILURES });
				if (failures >= MAX_READ_FAILURES) return;
			}
		} finally {
			attempt.polling = false;
		}
	}

	/** Reads one run, and the list of runs when that fails. Only a list without the run shows that it is gone. */
	async function readRun(attempt: Attempt, runId: string): Promise<string | null> {
		let run: PlanRun | undefined;
		try {
			run = await getPlanRun(client, { runId });
		} catch {
			try {
				run = (await listPlanRuns(client)).find((candidate) => candidate.runId === runId);
			} catch (cause) {
				return `The run could not be read. It goes on without this view. ${messageFromError(cause)}`;
			}
		}
		if (active !== attempt || attempt.view.phase !== "running") return null;
		if (run) {
			if (attempt.readFailed) update(attempt, { error: null });
			attempt.readFailed = false;
			follow(attempt, run);
			return null;
		}
		const last = attempt.view.run;
		update(attempt, { phase: "lost", error: RUN_LOST, paused: false });
		if (last) onFinished?.(last);
		return null;
	}

	/** Looks for the run of a start that was not answered with one. */
	async function findStarted(attempt: Attempt) {
		const { preview } = attempt.view;
		if (!preview) return;
		let runs: PlanRun[];
		try {
			runs = await listPlanRuns(client);
		} catch (cause) {
			update(attempt, { phase: "unknown", error: `${START_LOST} ${messageFromError(cause)}` });
			return;
		}
		if (active !== attempt) return;
		const run = runs.find((candidate) => !attempt.known.has(candidate.runId) && candidate.inputDigest === preview.inputDigest
			&& candidate.clusterContext === preview.clusterContext && candidate.kind === preview.kind);
		if (run) {
			update(attempt, { error: null });
			onStarted?.(run);
			follow(attempt, run);
		} else if (attempt.refusal !== null) update(attempt, { phase: "failed", error: attempt.refusal });
		else update(attempt, { phase: "unknown", error: START_LOST });
	}

	async function review(read: PlanRead, onFailure: PlanFailurePolicy = "stop") {
		if (isBusy()) return;
		const attempt = begin({ onFailure }, read);
		try {
			const preview = await read(onFailure);
			update(attempt, { phase: "ready", preview });
		} catch (cause) {
			update(attempt, { phase: "failed", error: messageFromError(cause) });
		}
	}

	return {
		subscribe(listener: (view: PlanView | null) => void): () => void {
			listeners.add(listener);
			listener(active?.view ?? null);
			return () => void listeners.delete(listener);
		},
		review,
		async reviewAgain() {
			if (active?.read && active.view.phase !== "unknown") await review(active.read, active.view.onFailure);
		},
		/** The policy is part of what was reviewed, so another one needs another review. */
		async setFailurePolicy(onFailure: PlanFailurePolicy) {
			if (active?.read && active.view.phase === "ready" && active.view.onFailure !== onFailure) await review(active.read, onFailure);
		},
		async start() {
			const attempt = active;
			const reviewId = attempt?.view.preview?.reviewId;
			if (!attempt || !reviewId || attempt.view.phase !== "ready") return;
			update(attempt, { phase: "starting", error: null });
			try {
				attempt.known = new Set((await listPlanRuns(client)).map(({ runId }) => runId));
			} catch (cause) {
				// The review is still unused, so the user can confirm it again.
				update(attempt, { phase: "ready", error: `Nothing was started. The runs of this session could not be read. ${messageFromError(cause)}` });
				return;
			}
			if (active !== attempt) return;
			let run: PlanRun;
			try {
				run = await startPlan(client, { reviewId });
			} catch (cause) {
				// Only an answer from the backend is a refusal. Any other error leaves the start open.
				attempt.refusal = isAppError(cause) ? messageFromError(cause) : null;
				await findStarted(attempt);
				return;
			}
			if (active !== attempt) return;
			onStarted?.(run);
			follow(attempt, run);
		},
		async stop() {
			const attempt = active;
			const run = attempt?.view.run;
			if (!attempt || !run || attempt.view.phase !== "running" || attempt.view.stopping || run.state !== "running") return;
			update(attempt, { stopping: true, error: null });
			try {
				const answer = await stopPlanRun(client, { runId: run.runId });
				update(attempt, { stopping: false });
				if (attempt.view.phase === "running") follow(attempt, answer);
			} catch (cause) {
				update(attempt, { stopping: false });
				if (attempt.view.phase === "running") update(attempt, { error: `The stop could not be confirmed. ${messageFromError(cause)}` });
			}
		},
		async check() {
			const attempt = active;
			if (!attempt) return;
			if (attempt.view.phase === "unknown") {
				await findStarted(attempt);
				return;
			}
			const { run } = attempt.view;
			if (attempt.view.phase !== "running" || !attempt.view.paused || !run) return;
			update(attempt, { paused: false });
			const error = await readRun(attempt, run.runId);
			if (error === null) return;
			attempt.readFailed = true;
			update(attempt, { error, paused: true });
		},
		/** Follows a run that this backend session already has. Resolves to why the runs could not be read. */
		async reconnect(match: (run: PlanRun) => boolean): Promise<string | null> {
			const started = generation;
			let runs: PlanRun[];
			try {
				runs = (await listPlanRuns(client)).filter(match);
			} catch (cause) {
				return messageFromError(cause);
			}
			const run = runs.find(isActiveRun) ?? runs[0];
			if (!run || active || generation !== started) return null;
			const running = isActiveRun(run);
			const attempt = begin({ phase: running ? "running" : "finished", open: false, run }, null);
			if (running) void poll(attempt);
			return null;
		},
		open() {
			if (active) update(active, { open: true });
		},
		close() {
			if (!active || active.view.phase === "starting") return;
			if (active.view.run) update(active, { open: false });
			else {
				generation += 1;
				active = null;
				publish();
			}
		},
		reset() {
			generation += 1;
			if (!active) return;
			active = null;
			publish();
		},
	};
}
