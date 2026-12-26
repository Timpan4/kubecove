import { messageFromError } from "@/lib/error-redaction";
import type { HelmOperationPreview, HelmOperationRun } from "@/lib/helm-operations-types";
import { isAppError } from "@/lib/tauri";
import { getHelmOperationRun, listHelmOperationRuns, startHelmOperation, stopHelmOperationRun } from "@/lib/tauri-helm-operations";
import type { TauriClient } from "@/lib/tauri-runtime";
import { isActiveRun, releaseName } from "./helm-operations-model";

// ADR 0050: one review, at most one start, then the run that the backend session owns. Helm has its own
// executor, so this follows `list_helm_operation_runs` as `features/plans` follows the Plan runs.

export type HelmPhase =
	| "checking"
	/** The review was read. Without its `reviewId` nothing can be confirmed. */
	| "ready"
	/** No review could be read. The form shows why. */
	| "failed"
	| "starting"
	/** The backend refused the start and wrote nothing. The review is used. */
	| "refused"
	/** The answer to the start was lost, and no run shows that it arrived. */
	| "unknown"
	| "running"
	| "finished"
	/** The backend no longer has the run. */
	| "lost";

export interface HelmOperationView {
	phase: HelmPhase;
	preview: HelmOperationPreview | null;
	run: HelmOperationRun | null;
	error: string | null;
	/** A stop was sent and not answered yet. */
	stopping: boolean;
	/** The run could not be read several times, so the polling ended. */
	paused: boolean;
}

export interface HelmSessionOptions {
	client: TauriClient;
	/** The run ended or was lost. The release may have changed in both cases. */
	onFinished?: (run: HelmOperationRun) => void;
	wait?: (milliseconds: number) => Promise<void>;
}

interface Attempt {
	view: HelmOperationView;
	/** Runs that existed before the start, so an earlier run of this release is not taken for this one. */
	known: ReadonlySet<string>;
	polling: boolean;
	/** The shown error is about reading the run, so the next read that works removes it. */
	readFailed: boolean;
}

export type HelmOperationSession = ReturnType<typeof createHelmOperationSession>;

const POLL_INTERVAL = 1_000;
export const MAX_READ_FAILURES = 5;
const START_LOST = "The answer was lost, so this operation may or may not have started. KubeCove does not start it again. Check again, and check the release before you start a new review.";

const pause = (milliseconds: number) => new Promise<void>((resolve) => setTimeout(resolve, milliseconds));
const progress = ({ state }: HelmOperationRun) => (state === "running" ? 0 : state === "stopping" ? 1 : 2);
/** Only this text promises that nothing was written. Any other error leaves the start open. */
const isRefusal = (cause: unknown) => isAppError(cause) && cause.message.startsWith("Nothing was written.");
const sameOperation = (run: HelmOperationRun, preview: HelmOperationPreview) => run.operation === preview.operation
	&& run.target.clusterContext === preview.target.clusterContext && releaseName(run.target) === releaseName(preview.target);

export function createHelmOperationSession({ client, onFinished, wait = pause }: HelmSessionOptions) {
	const listeners = new Set<(view: HelmOperationView | null) => void>();
	let active: Attempt | null = null;
	/** Changes with every reset and review, so an answer that comes too late finds another number. */
	let generation = 0;

	function publish() {
		for (const listener of listeners) listener(active?.view ?? null);
	}
	function update(attempt: Attempt, view: Partial<HelmOperationView>) {
		if (active !== attempt) return;
		attempt.view = { ...attempt.view, ...view };
		publish();
	}
	function begin(view: Partial<HelmOperationView>): Attempt {
		generation += 1;
		active = {
			view: { phase: "checking", preview: null, run: null, error: null, stopping: false, paused: false, ...view },
			known: new Set(), polling: false, readFailed: false,
		};
		publish();
		return active;
	}
	const isBusy = () => active !== null && ["starting", "running"].includes(active.view.phase);
	function clear() {
		generation += 1;
		if (!active) return;
		active = null;
		publish();
	}

	/** Shows what was read. A read that is older than a stop never takes the stop back. */
	function follow(attempt: Attempt, answer: HelmOperationRun) {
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
				const error = await readRun(attempt, attempt.view.run.runId);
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
		let run: HelmOperationRun | undefined;
		try {
			run = await getHelmOperationRun(client, { runId });
		} catch {
			try {
				run = (await listHelmOperationRuns(client)).find((candidate) => candidate.runId === runId);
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
		update(attempt, { phase: "lost", error: null, paused: false });
		if (last) onFinished?.(last);
		return null;
	}

	/** Looks for the run of a start that was not answered with one. */
	async function findStarted(attempt: Attempt) {
		const { preview } = attempt.view;
		if (!preview) return;
		let runs: HelmOperationRun[];
		try {
			runs = await listHelmOperationRuns(client);
		} catch (cause) {
			update(attempt, { phase: "unknown", error: `${START_LOST} ${messageFromError(cause)}` });
			return;
		}
		if (active !== attempt) return;
		const run = runs.find((candidate) => !attempt.known.has(candidate.runId) && sameOperation(candidate, preview));
		if (!run) {
			update(attempt, { phase: "unknown", error: START_LOST });
			return;
		}
		update(attempt, { error: null });
		follow(attempt, run);
	}

	return {
		subscribe(listener: (view: HelmOperationView | null) => void): () => void {
			listeners.add(listener);
			listener(active?.view ?? null);
			return () => void listeners.delete(listener);
		},
		/** A late answer is dropped. Does nothing while this session starts or follows a run. */
		async review(read: () => Promise<HelmOperationPreview>) {
			if (isBusy()) return;
			const attempt = begin({});
			try {
				const preview = await read();
				update(attempt, { phase: "ready", preview });
			} catch (cause) {
				update(attempt, { phase: "failed", error: messageFromError(cause) });
			}
		},
		async start() {
			const attempt = active;
			const reviewId = attempt?.view.preview?.reviewId;
			if (!attempt || !reviewId || attempt.view.phase !== "ready") return;
			update(attempt, { phase: "starting", error: null });
			try {
				attempt.known = new Set((await listHelmOperationRuns(client)).map(({ runId }) => runId));
			} catch (cause) {
				// The review is still unused, so the user can confirm it again.
				update(attempt, { phase: "ready", error: `Nothing was started. The runs of this session could not be read. ${messageFromError(cause)}` });
				return;
			}
			if (active !== attempt) return;
			try {
				const run = await startHelmOperation(client, { reviewId });
				follow(attempt, run);
			} catch (cause) {
				if (isRefusal(cause)) update(attempt, { phase: "refused", error: messageFromError(cause) });
				else await findStarted(attempt);
			}
		},
		async stop() {
			const attempt = active;
			const run = attempt?.view.run;
			if (!attempt || !run || attempt.view.phase !== "running" || attempt.view.stopping || run.state !== "running") return;
			update(attempt, { stopping: true, error: null });
			try {
				const answer = await stopHelmOperationRun(client, { runId: run.runId });
				update(attempt, { stopping: false });
				if (attempt.view.phase === "running") follow(attempt, answer);
			} catch (cause) {
				update(attempt, { stopping: false });
				if (attempt.view.phase === "running") update(attempt, { error: `The stop could not be confirmed. ${messageFromError(cause)}` });
			}
		},
		/** Reads again after a lost start answer or a lost connection. Never starts anything. */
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
			if (error === null) {
				if (attempt.view.phase === "running") void poll(attempt);
				return;
			}
			attempt.readFailed = true;
			update(attempt, { error, paused: true });
		},
		/** Follows a run that this backend session already has. Resolves to why the runs could not be read. */
		async reconnect(match: (run: HelmOperationRun) => boolean): Promise<string | null> {
			const started = generation;
			let runs: HelmOperationRun[];
			try {
				runs = (await listHelmOperationRuns(client)).filter(match);
			} catch (cause) {
				return messageFromError(cause);
			}
			const run = runs.find(isActiveRun) ?? runs[0];
			if (!run || active || generation !== started) return null;
			const running = isActiveRun(run);
			const attempt = begin({ phase: running ? "running" : "finished", run });
			if (running) void poll(attempt);
			return null;
		},
		/** Back to the form. A start that is under way cannot be left. */
		change() {
			if (!isBusy()) clear();
		},
		/** Drops everything on this side and ends the polling. The backend keeps the run. */
		reset: clear,
	};
}
