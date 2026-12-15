import type { TauriClient } from "./tauri-runtime";
import { closeStreamChannel, createStreamChannel, stopStream } from "./tauri-streams";
import type { StreamMessage } from "./types";

type Channel = ReturnType<typeof createStreamChannel>;
type Opening = { kind: "opening"; channel: Channel };
type Running = { kind: "running"; channel: Channel; id: string };
type Attempt = { kind: "prepared" } | Opening | Running | { kind: "closed" };

function running(opening: Opening, id: string): Running {
	return { kind: "running", channel: opening.channel, id };
}

export interface ActiveWatch {
	close(): void;
	ended(): void;
}

// Install the handle before invoking the backend. A stream can report its end
// synchronously, before the start promise supplies an ID.
export function createWatchAttempt(
	client: TauriClient,
	receive: (message: StreamMessage) => void,
	openChannel = createStreamChannel,
) {
	let state: Attempt = { kind: "prepared" };
	const channel = openChannel((message) => {
		if (state.kind === "opening" || state.kind === "running") receive(message);
	}, client);

	function stop(id: string) {
		void stopStream(client, id).catch(() => {});
	}

	function retire() {
		const previous = state;
		if (previous.kind === "closed") return;
		state = { kind: "closed" };
		closeStreamChannel(channel);
		return previous;
	}

	const watch: ActiveWatch = {
		close() {
			const previous = retire();
			if (previous?.kind === "running") stop(previous.id);
		},
		ended: retire,
	};
	return {
		watch,
		start(invoke: (channel: Channel) => Promise<string>, failed: (cause: unknown) => void) {
			if (state.kind !== "prepared") return;
			state = { kind: "opening", channel };
			void invoke(channel).then((id) => {
				if (state.kind === "opening") state = running(state, id);
				else stop(id);
			}).catch((cause: unknown) => {
				if (state.kind !== "opening") return;
				watch.close();
				failed(cause);
			});
		},
	};
}
