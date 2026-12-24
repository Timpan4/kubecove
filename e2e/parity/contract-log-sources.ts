import { type StepParsers, boolean, count, oneOf, plainString, string, strings, withOptional } from "./contract-values";

export const logSourcesSteps = {
	/** Drives the "logs-pods" stream: one replaced Pod, a rollout of two Pods, a reconnect with a gap, a Pod with only a new container, a Pod over the stream limit, or a burst of lines. */
	logPodsEvent: (item) => ({ event: oneOf(["roll", "rollout", "reconnect", "sidecar", "crowd", "flood"], item.event, "a Pod log event") }),
	/** `pod` and `container` flip one checkbox of the open picker, named as it is labelled. */
	logSourcesControl: (item) => withOptional({
		operation: oneOf(["open", "close", "follow", "pod", "container"], item.operation, "a log source control"),
	}, { name: item.name !== undefined ? string(item.name) : undefined }),
	/** Each source of the open picker as `Pod/container: state`, in order. */
	expectLogSources: (item) => ({ sources: strings(item.sources, true), follow: boolean(item.follow) }),
	/**
	 * What the selection covers: the Pods trigger's text and accessible name, the live state and
	 * the notice that nothing is selected (empty when absent). `coverage` needs the open picker.
	 */
	expectLogSelection: (item) => withOptional({
		pods: string(item.pods), name: string(item.name), state: oneOf(["Live", "Not reading"], item.state, "a log selection state"), notice: plainString(item.notice),
	}, { coverage: item.coverage !== undefined ? string(item.coverage) : undefined }),
	/** What the view says it lacks and how to read it. Empty means nothing is shown. */
	expectLogNotices: (item) => ({ problems: plainString(item.problems), notes: plainString(item.notes) }),
	/** The source label of each rendered row, in display order. The UID and container must show in full. */
	expectLogRowSources: (item) => ({ sources: strings(item.sources, true) }),
	/** The exact stream that an open row's line came from. */
	expectLogIdentity: (item) => ({ line: string(item.line), identity: string(item.identity) }),
	/** Pod log streams the backend still runs. */
	expectLogPodStreams: (item) => ({ count: count(item.count) }),
} satisfies StepParsers;
