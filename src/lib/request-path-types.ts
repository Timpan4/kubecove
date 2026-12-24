import type { LogTimeRange } from "./log-types";

/** The configured path of a request from an Ingress or Service to Pods. It never describes observed traffic. */
export interface RequestPath {
	clusterContext: string;
	kind: string;
	namespace: string;
	name: string;
	uid: string | null;
	readAt: string;
	/** Host and path backends of an Ingress. Empty for a Service. */
	routes: RequestRoute[];
	omittedRoutes: number;
	services: ServicePath[];
	omittedServices: number;
}

export interface RequestRoute {
	label: string;
	backend: string;
	/** The Service this route names, or null when its backend is not a Service. */
	service: string | null;
	finding: PathFinding | null;
	/** The outcome when nothing was found. It names the backend and claims no traffic. */
	clear: string | null;
}

export interface ServicePath {
	service: PathObject;
	serviceType: string;
	/** Wording for headless, selectorless and ExternalName Services. */
	note: string | null;
	summary: string;
	/** The first break in path order, then warnings and unverified parts. */
	findings: PathFinding[];
	steps: PathStep[];
	/** Where to continue from the findings. Absent when there are none, or no Pod to name. */
	related?: PathRelated;
}

/** The exact Pods behind the findings, and the time in which to read them. */
export interface PathRelated {
	/** The Pods that a finding names come first. */
	pods: PathObject[];
	omitted: number;
	change: PathChange | null;
	/** From the change, else from the oldest listed Pod, to this read. */
	window: LogTimeRange | null;
	gaps: string[];
}

/** The rollout that created the first of the related Pods. */
export interface PathChange {
	workload: PathObject;
	revision: string | null;
	/** When the ReplicaSet of that revision was created. */
	createdAt: string | null;
}

export interface PathStep {
	label: string;
	value: string;
	objects: PathObject[];
	omitted: number;
}

export interface PathObject {
	apiVersion: string;
	kind: string;
	namespace: string;
	name: string;
	uid: string | null;
	detail: string | null;
}

export interface PathFinding {
	code:
		| "backendUnsupported"
		| "backendServiceMissing"
		| "backendPortMissing"
		| "selectorMatchesNoPod"
		| "noReadyPod"
		| "namedPortMissing"
		| "portNotDeclared"
		| "endpointsMissing"
		| "endpointsOutdated"
		| "endpointPortDiffers"
		| "readIncomplete";
	severity: "break" | "warning" | "unverified";
	message: string;
	/** The object to open next. */
	next: PathObject | null;
}
