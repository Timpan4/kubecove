export interface LogTimeRange {
	/** Inclusive RFC 3339 start and exclusive end. */
	start: string;
	end: string;
}

export interface PodLogStreamRequest {
	previous?: boolean;
	batchLines?: boolean;
	clusterContext: string;
	kubeconfigEnvVar?: string;
	namespace: string;
	podName: string;
	/** The Pod the view shows. A Pod that took over its name is refused. */
	podUid?: string;
	container?: string;
	tailLines?: number;
	sinceSeconds?: number;
	timeRange?: LogTimeRange;
}

export interface AggregatedLogStreamRequest {
	batchLines?: boolean;
	clusterContext: string;
	kubeconfigEnvVar?: string;
	namespace: string;
	targetKind: "Deployment" | "StatefulSet" | "Service";
	targetName: string;
	tailLines?: number;
	sinceSeconds?: number;
	timeRange?: LogTimeRange;
	/** Sending a selection also asks for `logSources` messages. */
	selection?: LogSourceSelection;
}

export interface LogLineSource {
	podName: string;
	/** Pod names are reused, so the UID tells a replaced Pod from its successor. */
	podUid?: string;
	container?: string;
	/** How often the container had restarted when its log opened. */
	restart?: number;
}

/** Which Pods and containers an aggregate log stream reads. */
export interface LogSourceSelection {
	/** Follow reads every Pod except the excluded UIDs. Pinned reads only the listed UIDs. */
	pods: { mode: "follow"; excluded: string[] } | { mode: "pinned"; uids: string[] };
	/** Container names left out in every Pod. */
	excludedContainers: string[];
}

export type LogSourceStatus =
	| "connecting"
	| "streaming"
	| "complete"
	| "waiting"
	| "denied"
	| "failed"
	| "ended"
	| "left"
	| "overLimit"
	| "excluded"
	| "notFollowed"
	/** Joined later, and its owner could not be verified. Only a pinned selection reads it. */
	| "unverified";

export interface LogSourceState {
	podName: string;
	podUid?: string;
	container: string;
	status: LogSourceStatus;
	message?: string;
	/** The Pod joined after the stream started. */
	joined?: boolean;
	/** When it joined, RFC 3339. */
	joinedAt?: string;
	/** The stream reconnected, so lines between the two reads may be missing. */
	gap?: boolean;
	/** When it last reconnected, RFC 3339. */
	gapAt?: string;
	/** How often the container had restarted when its log opened. */
	restart?: number;
	/** Seconds the line timestamps are ahead of their arrival. Negative when behind. */
	clockOffset?: number;
}

/** Every source of an aggregate stream. Each message replaces the last one. */
export interface LogSourcesMessage {
	type: "logSources";
	streamId: string;
	sources: LogSourceState[];
	/** Sources left out of `sources` to bound the message. */
	unlisted: number;
	/** The most sources read in parallel. */
	limit: number;
	/** Why the Pods could not be verified as the workload's own. */
	unverified?: string;
}
