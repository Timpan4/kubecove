export interface WorkspaceTransitionHooks<T> {
	suspend: () => Promise<void> | void;
	cancel: () => Promise<void>;
	apply: (destination: T) => void;
	resume: () => void;
	onCancelError?: (error: Error) => void;
}

export interface WorkspaceTransitionCoordinator<T> {
	request: (destination: T, beforeApply?: () => Promise<boolean>) => Promise<void>;
	isPending: () => boolean;
}

export async function cancelWorkspaceWork(
	cancelQueries: () => Promise<void>,
	cancelBackend: () => Promise<void>,
): Promise<void> {
	try {
		void cancelQueries().catch(() => undefined);
	} catch {
		// Query cancellation is best-effort; backend cancellation owns the abort boundary.
	}
	await cancelBackend();
}

export function createWorkspaceTransitionCoordinator<T>(
	hooks: WorkspaceTransitionHooks<T>,
): WorkspaceTransitionCoordinator<T> {
	type Request = { destination: T; beforeApply?: () => Promise<boolean>; failure?: { error: unknown } };
	let latest: Request | undefined;
	let running: Promise<void> | null = null;

	async function run() {
		while (latest !== undefined) {
			try {
				try {
					await hooks.suspend();
				} catch (error) {
					hooks.onCancelError?.(
						error instanceof Error ? error : new Error(String(error)),
					);
				}
				try {
					await hooks.cancel();
				} catch (error) {
					hooks.onCancelError?.(
						error instanceof Error ? error : new Error(String(error)),
					);
				}
				const request = latest;
				latest = undefined;
				try {
					if (request.beforeApply && !(await request.beforeApply())) continue;
				} catch (error) {
					request.failure = { error };
					continue;
				}
				if (latest === undefined) {
					const { destination } = request;
					try {
						hooks.apply(destination);
					} catch (error) {
						hooks.onCancelError?.(
							error instanceof Error ? error : new Error(String(error)),
						);
					}
				}
			} finally {
				hooks.resume();
			}
		}
	}

	function start() {
		const drain = run();
		let completion!: Promise<void>;
		completion = drain.finally(() => {
			if (running !== completion) return;
			running = null;
			if (latest !== undefined) start();
		});
		running = completion;
	}

	async function waitForIdle() {
		while (running) await running;
	}

	return {
		async request(destination, beforeApply) {
			const request: Request = { destination, beforeApply };
			latest = request;
			if (!running) start();
			await waitForIdle();
			if (request.failure) throw request.failure.error;
		},
		isPending: () => running !== null,
	};
}
