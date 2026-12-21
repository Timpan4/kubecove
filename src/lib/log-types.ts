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
}

export interface LogLineSource {
	podName: string;
	container?: string;
}
